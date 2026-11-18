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
 * byte 6; byte 7 is 0x55 when the command was carried out (0x0f when it was
 * refused, for instance before the keyboard has measured its battery). The
 * battery status has the charge (0-100 %) in byte 8 and the charger state in
 * byte 9 (0 on battery, 1 charging, 2 full).
 *
 * The dongle answers 0xd0 itself, and sends one by itself when its link state
 * changes: byte 13 is 0x02 while it has no link to the keyboard (keyboard off,
 * or on USB). 0x00 means connected, but also "never connected": a dongle that
 * powers up without the keyboard reports 0x00 and keeps it when the keyboard
 * later connects. So the driver takes the link as up only once the keyboard
 * answers, and as down when byte 13 is not 0x00 or after RDM_MAX_FAILS polls
 * without any answer. It reports this as the USB interface's wireless_status,
 * so user space hides the battery of a keyboard that is not connected.
 *
 * A lost answer does not hide the battery: it is retried after RDM_RETRY_MS,
 * and the battery is marked not present only after RDM_MAX_FAILS polls in a
 * row without the battery status, or at once when the dongle reports no link.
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
#define RDM_LINK_UNKNOWN	0xff

#define RDM_SIZE_BYTE		4
#define RDM_STATUS_BYTE		7
#define RDM_STATUS_OK		0x55
#define RDM_CAPACITY_BYTE	8
#define RDM_CHARGE_BYTE		9
#define RDM_ANSWER_LEN		(RDM_LINK_BYTE + 1)

#define RDM_CHARGE_DISCHARGING	0
#define RDM_CHARGE_CHARGING	1
#define RDM_CHARGE_FULL		2

/* Over the air an answer takes up to two connection events of 100 ms */
#define RDM_TIMEOUT_MS		1000
#define RDM_FIRST_POLL_MS	2000
/* After a poll without the battery status */
#define RDM_RETRY_MS		5000
/* While the dongle reports 0x00 but the keyboard does not answer */
#define RDM_SEARCH_MS		10000
#define RDM_POLL_MS		60000
#define RDM_MAX_FAILS		3

struct rdm_device {
	struct hid_device *hdev;
	/* Registered once the keyboard first answers */
	struct power_supply *battery;
	struct power_supply_desc battery_desc;
	struct delayed_work work;
	struct completion done;
	/* The dongle: report the radio link as wireless_status */
	bool dongle;
	/* Protects expect, answer, link, present, capacity, charge, removed */
	spinlock_t lock;
	u8 *buf;
	size_t len;
	u8 expect;
	u8 answer[RDM_ANSWER_LEN];
	/* Byte 13 of the dongle's last 0xd0 */
	u8 link;
	bool present;
	u8 capacity;
	u8 charge;
	bool removed;
	/* Only used by the work */
	unsigned int fails;	/* polls in a row without the battery status */
	unsigned int silent;	/* polls in a row without any answer */
	enum usb_wireless_status wireless;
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
 * Send one command and wait for its answer: 0 once it is in rdm->answer
 * (carried out or refused, see rdm_done()).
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
	if (ret >= 0) {
		ret = 0;
		if (!wait_for_completion_timeout(&rdm->done,
						 msecs_to_jiffies(RDM_TIMEOUT_MS)))
			ret = -ETIMEDOUT;
	}

	spin_lock_irqsave(&rdm->lock, flags);
	rdm->expect = 0;
	spin_unlock_irqrestore(&rdm->lock, flags);
	return ret;
}

/* The keyboard carried out the command whose answer is in rdm->answer */
static bool rdm_done(struct rdm_device *rdm)
{
	return rdm->answer[RDM_STATUS_BYTE] == RDM_STATUS_OK;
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

/* The dongle's link byte, asked for now: an 0xd0 may have been missed */
static bool rdm_dongle_linked(struct rdm_device *rdm)
{
	unsigned long flags;
	bool linked;
	int ret;

	ret = rdm_command(rdm, RDM_DONGLE_STATUS);
	spin_lock_irqsave(&rdm->lock, flags);
	if (!ret)
		rdm->link = rdm->answer[RDM_LINK_BYTE];
	linked = rdm->link == RDM_LINK_CONNECTED;
	spin_unlock_irqrestore(&rdm->lock, flags);
	if (ret)
		hid_dbg(rdm->hdev, "no link status: %d\n", ret);
	return linked;
}

static void rdm_battery_work(struct work_struct *work)
{
	struct rdm_device *rdm = container_of(to_delayed_work(work),
					      struct rdm_device, work);
	enum usb_wireless_status wireless = rdm->wireless;
	bool linked = true, answered = false, got = false;
	bool changed, present;
	unsigned int delay;
	unsigned long flags;
	u8 capacity = 0, charge = 0;

	if (rdm->dongle)
		linked = rdm_dongle_linked(rdm);

	/* Any answer, even a refusal, shows that the keyboard is linked */
	if (linked && !rdm_command(rdm, RDM_CMD_START)) {
		answered = true;
		if (rdm_done(rdm) && !rdm_command(rdm, RDM_CMD_BATTERY) &&
		    rdm_done(rdm)) {
			got = true;
			capacity = min_t(u8, rdm->answer[RDM_CAPACITY_BYTE],
					 100);
			charge = rdm->answer[RDM_CHARGE_BYTE];
		}
		rdm_command(rdm, RDM_CMD_STOP);
	}
	if (!got)
		hid_dbg(rdm->hdev, "no battery status (linked %d, answered %d)\n",
			linked, answered);

	rdm->silent = answered ? 0 : min(rdm->silent + 1, RDM_MAX_FAILS);
	rdm->fails = got ? 0 : min(rdm->fails + 1, RDM_MAX_FAILS);
	if (!linked) {
		rdm->fails = RDM_MAX_FAILS;
		wireless = USB_WIRELESS_STATUS_DISCONNECTED;
	} else if (answered) {
		wireless = USB_WIRELESS_STATUS_CONNECTED;
	} else if (rdm->silent >= RDM_MAX_FAILS) {
		wireless = USB_WIRELESS_STATUS_DISCONNECTED;
	}

	/* Without a link the dongle reports when it comes back */
	if (got || !linked)
		delay = RDM_POLL_MS;
	else if (rdm->fails < RDM_MAX_FAILS)
		delay = RDM_RETRY_MS;
	else if (rdm->dongle && rdm->silent >= RDM_MAX_FAILS)
		delay = RDM_SEARCH_MS;
	else
		delay = RDM_POLL_MS;

	spin_lock_irqsave(&rdm->lock, flags);
	present = got || (rdm->present && rdm->fails < RDM_MAX_FAILS);
	changed = rdm->present != present ||
		  (got && (rdm->capacity != capacity ||
			   rdm->charge != charge));
	rdm->present = present;
	if (got) {
		rdm->capacity = capacity;
		rdm->charge = charge;
	}
	if (!rdm->removed)
		schedule_delayed_work(&rdm->work, msecs_to_jiffies(delay));
	spin_unlock_irqrestore(&rdm->lock, flags);

	if (rdm->dongle && wireless != rdm->wireless) {
		rdm->wireless = wireless;
		usb_set_wireless_status(to_usb_interface(rdm->hdev->dev.parent),
					wireless);
	}

	if (got && !rdm->battery)
		rdm_battery_register(rdm);
	else if (changed && rdm->battery)
		power_supply_changed(rdm->battery);
}

static int rdm_raw_event(struct hid_device *hdev, struct hid_report *report,
			 u8 *data, int size)
{
	struct rdm_device *rdm = hid_get_drvdata(hdev);
	unsigned long flags;

	if (!rdm || size < RDM_ANSWER_LEN || data[0] != RDM_PREFIX)
		return 0;

	spin_lock_irqsave(&rdm->lock, flags);
	if (rdm->expect && data[1] == rdm->expect) {
		memcpy(rdm->answer, data, RDM_ANSWER_LEN);
		rdm->expect = 0;
		complete(&rdm->done);
	} else if (data[1] == RDM_DONGLE_STATUS && rdm->dongle &&
		   data[RDM_LINK_BYTE] != rdm->link && !rdm->removed) {
		/* The link to the keyboard came or went: ask now */
		rdm->link = data[RDM_LINK_BYTE];
		mod_delayed_work(system_wq, &rdm->work, 0);
	}
	spin_unlock_irqrestore(&rdm->lock, flags);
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
	rdm->link = RDM_LINK_UNKNOWN;
	rdm->wireless = USB_WIRELESS_STATUS_NA;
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
