---
title: Send qualified calls to Google Ads as conversions
description: Tell Google which ad calls became quotes or jobs, and what they were worth, so it stops optimizing for wrong numbers.
---

Google Ads counts every call from a call extension or website number the same way:
a wrong number, a spam call and a $6,000 job are each one conversion. This guide sets
up VisiConvert so Google only hears about the calls that turned into work, with the
value of that work.

It uses [pipeline conversions](/guides/pipeline-conversions/). The steps work the same
in hosted and self-hosted workspaces.

## How it works

1. A visitor clicks your Google ad. The [website tracker](/guides/website-tracking/)
   records the visit and its Google click ID (gclid, gbraid or wbraid).
2. The site shows them a [tracking number](/guides/dynamic-numbers/) from your pool.
   When they call it, VisiConvert ties the call to that visit by timing.
3. When the call turns into work, your CRM, booking tool or script posts an event such
   as `quote_sent` or `order`, with its value. It names the caller by phone number.
4. VisiConvert matches the phone number to the call, finds the Google click behind it,
   and sends one conversion to Google Ads with the value.
5. Calls that never become work are never sent. A later change in value is sent as a
   restatement of the same conversion.

## Before you start

- The website tracker is installed and number swapping works. See
  [website tracking](/guides/website-tracking/) and [dynamic numbers](/guides/dynamic-numbers/).
- You can sign in to Google Ads as the workspace owner.
- Your system can make an HTTPS request when a quote or job is created. If it can't,
  an AI agent connected through [MCP](/agents/mcp/) can record events with
  `record_conversion_event`.

## 1. Connect Google Ads

Open **Conversions → Google Ads**, choose **Sign in with Google**, and pick the
advertising account that owns your conversion tracking. Choose **Use this advertising
account**. Connecting sends nothing. Details: [connect Google Ads](/guides/google-ads-connection/).

## 2. Allow calls matched by timing

Calls carry no click ID of their own. VisiConvert matches a call to the website visit
that was shown that tracking number. Turn on **Allow preparing calls with inferred
website attribution** under **Advanced destination settings**. Until you do, calls are
blocked with *Inferred call attribution requires explicit opt-in*.

## 3. Create the actions

On the **Actions** tab, add one action per step that means real work. For example:

| Key | Trigger | Counting | What your system posts |
|---|---|---|---|
| `quote_sent` | Posted by your system | Once per click | When you send a quote, with a fixed value if you like |
| `order` | Posted by your system | Every event | When a job is booked, with what it is worth |

Map each one to a Google Ads import conversion action, or choose **Create in Google
Ads** to make one. New actions start as **secondary**, so they report but do not
change bidding yet. Then choose **Check saved connection** on the Google Ads tab.

If you also want a conversion for every ad call, add an action with the trigger
**Each new attributed lead**. It waits 6 hours before sending and skips any inquiry
you mark spam or unqualified in that time, so wrong numbers can be marked first.

## 4. Choose the consent policy

On the **Overview** tab, keep **Send only leads with recorded advertising consent**, or,
if you do not advertise in the EEA, UK or Switzerland, choose **Not required** and
confirm it.

## 5. Test with a sample click ID

Test before you turn on automatic sending. Events recorded while sending is off are
kept for reporting and are **never sent later**, so nothing reaches Google.

1. Open your site with a made-up click ID on the address, for example
   `https://www.example.com/?gclid=visiconvert-test-1`. Any value up to 200 characters
   works.
2. Call the tracking number the page shows, from a phone you can name. Stay on for
   a few seconds.
3. In the **Lead inbox**, the new call's marketing source is `google_ads`. If it isn't,
   check the tracker and number swapping before going further.
4. Post a test event for that call:

   ```http
   POST /api/v1/conversion-events
   Authorization: Bearer vc_key_…

   {
     "action": "order",
     "external_id": "test-order-1",
     "match": {"phone": "+16025550105"},
     "value_minor": 50000
   }
   ```

   Use the number you called from, and an API key with `conversions:write`.
5. The response should show `"matched_by": "phone"` and a `lead_id`. On the **Events**
   tab, **Recent pipeline events** shows the event, matched to your call, with the
   reason *Recorded while automatic sending was off*. That means everything up to
   Google works.
6. Mark the test call as spam in the **Lead inbox** so it stays out of your reports.

If the event shows *No attributed lead matched this event*, check the phone number.
If it shows *No Google click*, the call did not pick up the visit; check number swapping.

Already sending? Mark the test call as spam in the **Lead inbox** **before** you post the event. The event
is then blocked with *The inquiry is marked spam* and is not sent.

## 6. Turn on sending

On the **Overview** tab, turn on **Google delivery** and **automatic sending**. The
same day, turn off any other tool that uploads to the same Google conversion actions,
or each job counts twice.

From now on, post an event whenever a call becomes a quote or a job. Watch the
**Events** tab for the first real ones. *Delivered* means Google processed the
upload; it can take a day or more to appear in Google Ads.

When the numbers look right, make the `order` action **primary** in Google Ads so
Smart Bidding optimizes for booked work instead of calls.

## Corrections

- **Value changed:** post the same `external_id` with the new `value_minor`. Google
  receives it as a restatement.
- **Job canceled:** post the same `external_id` with `"status": "canceled"`. Anything
  not yet sent stops. Google can't take back a conversion it already has, so the event
  is flagged in Conversions; adjust it in Google Ads.

## Microsoft Ads and Meta

The same actions can also send to [Microsoft Advertising](/guides/microsoft-ads-connection/),
matched by its click ID (msclkid), and to [Meta](/guides/meta-ads-connection/). Map each
action to a Microsoft goal or Meta event as well. Each platform only receives calls
that came from its own ads.
