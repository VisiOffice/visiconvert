---
title: Carrier fallback
description: Keep tracked calls ringing when VisiConvert is unreachable, and find the calls that went through the fallback.
---

Each tracking number's voice URL points at VisiConvert. If VisiConvert can't be reached (during a deploy, a server move, or a network or DNS outage), the carrier would normally play an error to the caller. To prevent that, VisiConvert sets the number's **voice fallback URL** to a forward that your carrier hosts. The forward rings the number's destination for 25 seconds, as the normal path does.

The fallback is only used when the carrier can't get an answer from VisiConvert. While VisiConvert is up, nothing changes.

## How it works

| Carrier | What VisiConvert creates in your account | Fallback URL |
|---|---|---|
| SignalWire | A cXML Script (LaML Bin) named `VisiConvert fallback <id>` containing `<Dial timeout="25">` to the destination | The script's `request_url` on your Space |
| Twilio | A published Studio Flow named `VisiConvert fallback <id>`. It has a single **Connect Call To** step that rings the destination for 25 seconds. | The Flow's webhook URL (`https://webhooks.twilio.com/...`) |

- **One forward per destination.** Numbers that ring the same business line share one forward. If a number's destination changes, the next sync points it at a forward for the new destination.
- **Cleanup.** A forward that no number has used for an hour is deleted, for example after its numbers are released. VisiConvert only deletes forwards it created and recorded. Your own bins, scripts and flows are never touched.
- **What VisiConvert never changes.** It only writes the fallback URL. It never changes a number's voice URL.
- **Numbers it skips:**
  - Numbers whose voice URL doesn't point at this workspace's VisiConvert webhook.
  - Numbers routed through a TwiML App or a SIP trunk.
  - Numbers that already have a fallback URL VisiConvert didn't create. These show as **Your own** and are left as they are.

Numbers bought through VisiConvert get the fallback when they are purchased. For numbers that existed before, the operator runs the backfill below.

## Status

**Tracking numbers → Carrier fallback** shows one of these states. `GET /api/v1/numbers` and `visiconvert numbers list` return the same state as `fallback`:

| Status | Meaning |
|---|---|
| Active (`active`) | A carrier-hosted forward to the current destination is set. |
| Out of date (`out_of_date`) | A forward is set, but it rings an earlier destination. Run the backfill. |
| Your own (`custom`) | The number has a fallback URL that VisiConvert didn't create. VisiConvert leaves it alone. |
| Not set (`none`) | No fallback is recorded, so callers would hear a carrier error if VisiConvert were down. |

The status shows what VisiConvert last set or saw at the carrier. Running the backfill checks it again.

## Operator backfill

The backfill is idempotent and only runs when you start it. It never runs on startup or deploy. Run it with the engine's normal private environment, which needs `DATABASE_URL`, `VISICONVERT_ENCRYPTION_KEY`, `VISICONVERT_API_KEY` and `PUBLIC_URL`. Start with a dry run:

```sh
convert-server backfill-carrier-fallback --dry-run
convert-server backfill-carrier-fallback --dry-run --workspace <workspace-id>
```

A dry run only reads from the carrier. It prints one line for each number, then one line for each forward that would be deleted, then a JSON summary:

```text
Dry run: no carrier changes will be made.
<workspace> signalwire +12025550142 -> +12025550100: create forward and set fallback
<workspace> signalwire +12025550143 -> +12025550100: set fallback to existing forward
<workspace> signalwire +12025550144 -> +12025550101: skip: keeps its own fallback URL (not created by VisiConvert)
<workspace> twilio +12025550145 -> +12025550100: skip: carrier voice URL does not point at VisiConvert
<workspace> signalwire +12025550146 -> +12025550102: up to date
<workspace> signalwire forward <sid> to +12025550199: delete (no number uses it)
{"dry_run":true,"numbers":5,"would_change":2,"unchanged_or_skipped":3,"errors":0,"forward_cleanup":1}
```

If the list looks right, run the same command without `--dry-run`. A second run should report `"changed":0`.

## Calls that use the fallback are not tracked

A call that rings through the fallback never reaches VisiConvert. It has no lead, no source or campaign, and no conversion. To find these calls, look in your carrier's call log for calls to the tracking number while VisiConvert was unavailable:

- **SignalWire:** open your Space and go to **Logs → Voice**, or list calls with the Compatibility API (`GET .../Calls?To=+1...`). A call answered by the fallback has a child call to the destination, and no VisiConvert lead exists for it.
- **Twilio:** open **Monitor → Logs → Calls** in the Console and filter by the tracking number. Calls that went through the fallback also appear under **Studio → Flows → VisiConvert fallback ... → Executions**.

Compare those calls with the lead inbox for the same period. You can add the ones you want to keep as leads manually.

## Test it

On one number, check the fallback in the carrier console: the voice fallback URL should be the forward described above. Then call the number while VisiConvert is stopped or blocked. The destination should ring, and no lead should appear. Twilio's use of a Studio Flow as a fallback URL is not something VisiConvert's tests can check, so confirm it with this live test before you rely on it.
