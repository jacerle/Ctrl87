# Ending a session (wrap-up)

Agents cannot see the user's token or usage limit. When the user says to wrap up (e.g. `"wrap up"` / `"avslutt nå"`):

1. Start no new tasks; finish the step in progress or stop at a safe point (never mid-write to a device).
2. Commit all work (never anything under `work/` or vendor material).
3. Update `docs/handover.md`: header line with date and time, what was done, the exact next step and its commands, and where the keyboard and dongle are now.
4. Commit the handover and confirm that `git status` is clean.

Also, without being asked: commit and update `docs/handover.md` after each finished milestone, so an abrupt end loses little.
