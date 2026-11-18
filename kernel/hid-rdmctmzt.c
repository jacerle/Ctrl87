// SPDX-License-Identifier: GPL-2.0-only
/*
 * HID driver for RDMCTMZT keyboards and their 2.4 GHz dongles (USB vendor
 * ID 0x36b0): the battery level.
 *
 * The keyboard firmware answers a battery query on its vendor channel, the
 * HID interface with the raw-HID application collection (usage page 0xff60,
 * usage 0x61, no report IDs): 32-byte reports on the dongle, 64-byte reports
 * on the keyboard over USB. The dongle passes the query to the keyboard over
 * the air and the answer back.
 *
 * Every request and answer starts with 0xaa and the command byte:
 *   0x10  start a session; other commands are only answered within one
 *   0x30  battery status
 *   0x11  end the session
 * Byte 4 of a request is the report size. An answer repeats the request up to
 * byte 6; byte 7 is 0x55 when the command was carried out. The battery status
 * has the charge (0-100 %) in byte 8 and the charger state in byte 9 (0 on
 * battery, 1 charging, 2 full).
 *
 * The dongle answers 0xd0 itself, and sends one by itself when the radio link
 * comes or goes: byte 13 is 0x00 while the keyboard is connected over the air,
 * 0x02 while it is not (for instance, while it is on USB). The driver reports
 * this as the USB interface's wireless_status, so user space hides the battery
 * of a keyboard that is not connected.
 */

#include <linux/completion.h>
#include <linux/device.h>
#include <linux/hid.h>
#include <linux/jiffies.h>
#include <linux/minmax.h>
#include <linux/module.h>
#include <linux/power_supply.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/usb.h>
#include <linux/workqueue.h>

#include "hid-ids.h"

#define RDM_VENDOR_USAGE	0xff600061

#define RDM_PREFIX		0xaa
#define RDM_CMD_START		0x10
#define RDM_CMD_STOP		0x11
#define RDM_CMD_BATTERY		0x30
/* The dongle's own link status, sent when the link changes */
#define RDM_DONGLE_STATUS	0xd0
#define RDM_LINK_BYTE		13
#define RDM_LINK_CONNECTED	0x00

#define RDM_SIZE_BYTE		4
#define RDM_STATUS_BYTE		7
#define RDM_STATUS_OK		0x55
#define RDM_CAPACITY_BYTE	8
#define RDM_CHARGE_BYTE		9
#define RDM_ANSWER_LEN		10

#define RDM_CHARGE_DISCHARGING	0
#define RDM_CHARGE_CHARGING	1
#define RDM_CHARGE_FULL		2

/* Over the air an answer takes up to two connection events of 100 ms */
#define RDM_TIMEOUT_MS		1000
#define RDM_FIRST_POLL_MS	2000
#define RDM_POLL_MS		60000

struct rdm_device {
	struct hid_device *hdev;
	/* Registered once the keyboard first answers */
	struct power_supply *battery;
	struct power_supply_desc battery_desc;
	struct delayed_work work;
	struct completion done;
	/* The dongle: report the radio link as wireless_status */
	bool dongle;
	/* Protects expect, answer, present, capacity, charge, link, removed */
	spinlock_t lock;
	u8 *buf;
	size_t len;
	u8 expect;
	u8 answer[RDM_ANSWER_LEN];
	bool present;
	u8 capacity;
	u8 charge;
	enum usb_wireless_status link;
	bool removed;
};

static const enum power_supply_property rdm_battery_props[] = {
	POWER_SUPPLY_PROP_PRESENT,
	POWER_SUPPLY_PROP_STATUS,
	POWER_SUPPLY_PROP_CAPACITY,
	POWER_SUPPLY_PROP_SCOPE,
	POWER_SUPPLY_PROP_MODEL_NAME,
};

static int rdm_battery_get_property(struct power_supply *psy,
				    enum power_supply_property psp,
				    union power_supply_propval *val)
{
	struct rdm_device *rdm = power_supply_get_drvdata(psy);
	unsigned long flags;
	int ret = 0;

	spin_lock_irqsave(&rdm->lock, flags);
	switch (psp) {
	case POWER_SUPPLY_PROP_PRESENT:
		val->intval = rdm->present;
		break;
	case POWER_SUPPLY_PROP_STATUS:
		if (!rdm->present)
			val->intval = POWER_SUPPLY_STATUS_UNKNOWN;
		else if (rdm->charge == RDM_CHARGE_FULL)
			val->intval = POWER_SUPPLY_STATUS_FULL;
		else if (rdm->charge == RDM_CHARGE_CHARGING)
			val->intval = POWER_SUPPLY_STATUS_CHARGING;
		else if (rdm->charge == RDM_CHARGE_DISCHARGING)
			val->intval = POWER_SUPPLY_STATUS_DISCHARGING;
		else
			val->intval = POWER_SUPPLY_STATUS_UNKNOWN;
		break;
	case POWER_SUPPLY_PROP_CAPACITY:
		if (rdm->present)
			val->intval = rdm->capacity;
		else
			ret = -ENODATA;
		break;
	case POWER_SUPPLY_PROP_SCOPE:
		val->intval = POWER_SUPPLY_SCOPE_DEVICE;
		break;
	case POWER_SUPPLY_PROP_MODEL_NAME:
		val->strval = rdm->hdev->name;
		break;
	default:
		ret = -EINVAL;
		break;
	}
	spin_unlock_irqrestore(&rdm->lock, flags);
	return ret;
}

/* Send one command; its answer arrives in rdm_raw_event() */
static int rdm_send(struct rdm_device *rdm, u8 cmd)
{
	memset(rdm->buf, 0, rdm->len);
	rdm->buf[0] = RDM_PREFIX;
	rdm->buf[1] = cmd;
	rdm->buf[RDM_SIZE_BYTE] = rdm->len;
	return hid_hw_output_report(rdm->hdev, rdm->buf, rdm->len);
}

/*
 * Send one command and wait for its answer: 0 if the keyboard carried it out,
 * the answer is then in rdm->answer.
 */
static int rdm_command(struct rdm_device *rdm, u8 cmd)
{
	unsigned long flags;
	int ret;

	spin_lock_irqsave(&rdm->lock, flags);
	rdm->expect = cmd;
	reinit_completion(&rdm->done);
	spin_unlock_irqrestore(&rdm->lock, flags);

	ret = rdm_send(rdm, cmd);
	if (ret < 0)
		goto out;
	if (!wait_for_completion_timeout(&rdm->done,
					 msecs_to_jiffies(RDM_TIMEOUT_MS))) {
		ret = -ETIMEDOUT;
		goto out;
	}
	ret = rdm->answer[RDM_STATUS_BYTE] == RDM_STATUS_OK ? 0 : -EIO;
out:
	spin_lock_irqsave(&rdm->lock, flags);
	rdm->expect = 0;
	spin_unlock_irqrestore(&rdm->lock, flags);
	return ret;
}

/*
 * Register the battery once the keyboard has answered: user space (UPower)
 * ignores a device battery whose capacity cannot be read when it appears.
 * Without an answer (the dongle with the keyboard on USB) there is none.
 */
static void rdm_battery_register(struct rdm_device *rdm)
{
	struct power_supply_config cfg = { .drv_data = rdm };
	struct power_supply *battery;

	battery = devm_power_supply_register(&rdm->hdev->dev,
					     &rdm->battery_desc, &cfg);
	if (IS_ERR(battery)) {
		hid_err(rdm->hdev, "cannot register the battery: %ld\n",
			PTR_ERR(battery));
		return;
	}
	power_supply_powers(battery, &rdm->hdev->dev);
	rdm->battery = battery;
}

static void rdm_battery_work(struct work_struct *work)
{
	struct rdm_device *rdm = container_of(to_delayed_work(work),
					      struct rdm_device, work);
	unsigned long flags;
	bool changed;
	u8 capacity = 0, charge = 0;
	int ret;

	/* A link report may have been missed (e.g. at probe): ask the dongle */
	if (rdm->dongle && rdm_send(rdm, RDM_DONGLE_STATUS) < 0)
		hid_dbg(rdm->hdev, "cannot query the link status\n");

	ret = rdm_command(rdm, RDM_CMD_START);
	if (!ret) {
		ret = rdm_command(rdm, RDM_CMD_BATTERY);
		if (!ret) {
			capacity = min_t(u8, rdm->answer[RDM_CAPACITY_BYTE],
					 100);
			charge = rdm->answer[RDM_CHARGE_BYTE];
		}
		rdm_command(rdm, RDM_CMD_STOP);
	}
	if (ret)
		hid_dbg(rdm->hdev, "no battery status: %d\n", ret);

	spin_lock_irqsave(&rdm->lock, flags);
	changed = rdm->present != !ret ||
		  (!ret && (rdm->capacity != capacity ||
			    rdm->charge != charge));
	rdm->present = !ret;
	if (!ret) {
		rdm->capacity = capacity;
		rdm->charge = charge;
	}
	if (!rdm->removed)
		schedule_delayed_work(&rdm->work,
				      msecs_to_jiffies(RDM_POLL_MS));
	spin_unlock_irqrestore(&rdm->lock, flags);

	if (!ret && !rdm->battery)
		rdm_battery_register(rdm);
	else if (changed && rdm->battery)
		power_supply_changed(rdm->battery);
}

static int rdm_raw_event(struct hid_device *hdev, struct hid_report *report,
			 u8 *data, int size)
{
	struct rdm_device *rdm = hid_get_drvdata(hdev);
	enum usb_wireless_status link = USB_WIRELESS_STATUS_NA;
	unsigned long flags;

	if (!rdm || size < RDM_ANSWER_LEN || data[0] != RDM_PREFIX)
		return 0;

	spin_lock_irqsave(&rdm->lock, flags);
	if (rdm->expect && data[1] == rdm->expect) {
		memcpy(rdm->answer, data, RDM_ANSWER_LEN);
		rdm->expect = 0;
		complete(&rdm->done);
	} else if (data[1] == RDM_DONGLE_STATUS && rdm->dongle &&
		   size > RDM_LINK_BYTE && !rdm->removed) {
		link = data[RDM_LINK_BYTE] == RDM_LINK_CONNECTED ?
		       USB_WIRELESS_STATUS_CONNECTED :
		       USB_WIRELESS_STATUS_DISCONNECTED;
		if (link != rdm->link) {
			rdm->link = link;
			/* The link to the keyboard came or went: ask now */
			mod_delayed_work(system_wq, &rdm->work, 0);
		} else {
			link = USB_WIRELESS_STATUS_NA;
		}
	}
	spin_unlock_irqrestore(&rdm->lock, flags);

	if (link != USB_WIRELESS_STATUS_NA)
		usb_set_wireless_status(to_usb_interface(hdev->dev.parent),
					link);
	return 0;
}

static bool rdm_is_vendor_interface(struct hid_device *hdev)
{
	unsigned int i;

	for (i = 0; i < hdev->maxcollection; i++)
		if (hdev->collection[i].type == HID_COLLECTION_APPLICATION &&
		    hdev->collection[i].usage == RDM_VENDOR_USAGE)
			return true;
	return false;
}

static int rdm_probe(struct hid_device *hdev, const struct hid_device_id *id)
{
	struct rdm_device *rdm;
	struct hid_report *report;
	int ret;

	ret = hid_parse(hdev);
	if (ret)
		return ret;

	ret = hid_hw_start(hdev, HID_CONNECT_DEFAULT);
	if (ret)
		return ret;

	/* Only the vendor interface has the query; the others work as usual */
	if (!rdm_is_vendor_interface(hdev))
		return 0;

	report = hdev->report_enum[HID_OUTPUT_REPORT].report_id_hash[0];
	if (!report || hid_report_len(report) < RDM_ANSWER_LEN) {
		hid_warn(hdev, "no output report for the battery query\n");
		return 0;
	}

	rdm = devm_kzalloc(&hdev->dev, sizeof(*rdm), GFP_KERNEL);
	if (!rdm) {
		ret = -ENOMEM;
		goto err_stop;
	}
	rdm->len = hid_report_len(report);
	rdm->buf = devm_kzalloc(&hdev->dev, rdm->len, GFP_KERNEL);
	if (!rdm->buf) {
		ret = -ENOMEM;
		goto err_stop;
	}
	rdm->hdev = hdev;
	rdm->dongle = hid_is_usb(hdev) &&
		      hdev->product == USB_DEVICE_ID_RDMCTMZT_DONGLE;
	spin_lock_init(&rdm->lock);
	init_completion(&rdm->done);
	INIT_DELAYED_WORK(&rdm->work, rdm_battery_work);

	rdm->battery_desc.name = devm_kasprintf(&hdev->dev, GFP_KERNEL,
						"rdmctmzt-%s-battery",
						dev_name(&hdev->dev));
	if (!rdm->battery_desc.name) {
		ret = -ENOMEM;
		goto err_stop;
	}
	rdm->battery_desc.type = POWER_SUPPLY_TYPE_BATTERY;
	rdm->battery_desc.properties = rdm_battery_props;
	rdm->battery_desc.num_properties = ARRAY_SIZE(rdm_battery_props);
	rdm->battery_desc.get_property = rdm_battery_get_property;

	/* Answers arrive as input reports, so keep the interface open */
	ret = hid_hw_open(hdev);
	if (ret)
		goto err_stop;

	hid_set_drvdata(hdev, rdm);
	schedule_delayed_work(&rdm->work, msecs_to_jiffies(RDM_FIRST_POLL_MS));
	return 0;

err_stop:
	hid_hw_stop(hdev);
	return ret;
}

static void rdm_remove(struct hid_device *hdev)
{
	struct rdm_device *rdm = hid_get_drvdata(hdev);
	unsigned long flags;

	if (rdm) {
		spin_lock_irqsave(&rdm->lock, flags);
		rdm->removed = true;
		spin_unlock_irqrestore(&rdm->lock, flags);
		cancel_delayed_work_sync(&rdm->work);
		hid_hw_close(hdev);
	}
	hid_hw_stop(hdev);
}

static const struct hid_device_id rdm_devices[] = {
	{ HID_USB_DEVICE(USB_VENDOR_ID_RDMCTMZT,
			 USB_DEVICE_ID_RDMCTMZT_DONGLE) },
	{ HID_USB_DEVICE(USB_VENDOR_ID_RDMCTMZT,
			 USB_DEVICE_ID_RDMCTMZT_CTRL87) },
	{ }
};
MODULE_DEVICE_TABLE(hid, rdm_devices);

static struct hid_driver rdm_driver = {
	.name = "rdmctmzt",
	.id_table = rdm_devices,
	.probe = rdm_probe,
	.remove = rdm_remove,
	.raw_event = rdm_raw_event,
};
module_hid_driver(rdm_driver);

MODULE_DESCRIPTION("HID driver for RDMCTMZT keyboards: battery level and link status");
MODULE_LICENSE("GPL");
