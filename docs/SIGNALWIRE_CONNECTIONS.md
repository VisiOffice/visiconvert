# SignalWire connections

SignalWire call tracking runs in the shared Rust engine for hosted and self-hosted workspaces. It uses the Compatibility API and cXML voice webhooks. Twilio and SignalWire can coexist in a workspace; every registered number has an explicit provider. Existing registrations remain Twilio.

## Connect an existing project

1. Configure an HTTPS `PUBLIC_URL` and retain `VISICONVERT_ENCRYPTION_KEY` in backups. New self-host installations generate the key; older installations can run `bash scripts/self-host.sh enable-connections`, then `up`.
2. Open **Connections → SignalWire** as the workspace owner (or self-hosted operator).
3. Enter the Space hostname, such as `your-space.signalwire.com`, the Project ID, an API token with access to account details and incoming number inventory, and the project's separate webhook signing key. Account retrieval requires Management scope. Use a dedicated project for each business and keep secrets out of chat, command arguments and source control.
4. Choose **Verify and connect SignalWire**. This checks account status and inventory access. The signing key is verified only when a signed callback arrives; an account connection is not proof of successful forwarding.
5. In **Tracking numbers**, select SignalWire, register a voice-capable US number already in that project, and choose its destination, source and campaign. Ownership is verified before saving. Numbers cannot forward to another registered tracking number.

Both secrets are encrypted with AES-256-GCM, bound to the workspace, Space, project, and credential purpose. APIs never return them. Rotation requires the current revision and clears callback readiness. Registered numbers prevent disconnecting or changing the project; rotating secrets for the same project remains possible.

## Configure and test one number

Connecting does not buy, release, or reconfigure numbers. Save the old routing before changing a number in SignalWire. If it currently uses Varda, SWML or an AI handler, replacing that handler changes the answering path.

Configure cXML handling with the displayed **incoming voice** and **call status** URLs, both HTTP POST:

```
https://YOUR_ENGINE/webhooks/signalwire/workspaces/WORKSPACE_ID/voice
https://YOUR_ENGINE/webhooks/signalwire/workspaces/WORKSPACE_ID/status
```

Use the displayed engine URLs; do not construct them from the billing/marketing domain. Keep the paths and query-free URLs exact. VisiConvert returns `<Dial>` with a signed completion callback and recording explicitly disabled.

Place a real call, answer at the forwarding destination, hang up and inspect the inquiry. Check the source/campaign, destination result and duration. “Destination answered” can mean voicemail or an IVR; it does not prove a human answered. Status callbacks are best effort. A received signed callback only verifies callback delivery/signing; it does not prove the destination rang. Configure independent carrier fallback before moving production calls: numbers bought through VisiConvert get a SignalWire-hosted fallback (a cXML Script that dials the destination), and `convert-server backfill-carrier-fallback --dry-run` lists what the operator backfill would set on existing numbers. See the docs site's carrier fallback guide.

For DNI, add the registered numbers to a site's pool and follow [DYNAMIC_NUMBERS.md](DYNAMIC_NUMBERS.md). Assignment, cooldown, late-call evidence, consent and fallback rules are shared across providers. Keep numbers dedicated to their pools. Verify a visit, number swap and real call on one site before expanding.

## CLI, MCP and public API

Credentials are configured through the workspace UI. Scoped API keys cannot save provider secrets.

```sh
visiconvert status
visiconvert numbers available --provider signalwire
visiconvert numbers add +12025550142 --provider signalwire \
  --forward-to +12025550143 --source "Yard signs" --campaign "Spring"
```

MCP exposes `list_signalwire_numbers`. Set `provider: "signalwire"` on `add_tracking_number`; writes still require `--allow-changes` and a `numbers:write` key. `get_status` returns both provider statuses and callback URLs. Agents must not ask users to paste credentials in chat or change production carrier routing without approval.

The v1 API provides `GET /api/v1/connections/signalwire` and `GET /api/v1/connections/signalwire/numbers` with `read` scope. Register numbers with `POST /api/v1/numbers`, `numbers:write`, and `provider: "signalwire"`. Omitted provider defaults to `twilio` for compatibility. Inventory returns the first page and `has_more`; registering an exact number performs a filtered ownership check. No SMS, recordings, transcription, porting or Google/Microsoft conversion delivery are included in this slice.

## Buy and release numbers

Owners can buy local numbers into the connected project instead of registering existing ones:

- `POST /api/v1/numbers/search` with `{"area_code":"213"}` lists available local voice numbers. With `{"kind":"toll_free"}` it lists toll-free numbers, optionally narrowed by prefix (`"area_code":"888"`; 800, 833, 844, 855, 866, 877 or 888). Nothing is reserved. Hosted workspaces pay more for toll-free numbers and their minutes on the current plan. A billing period that opened on an older plan bills them at local prices until the next period.
- `POST /api/v1/numbers/purchase` with a client-chosen `request_id` and the usual number fields buys the number, sets its voice and status webhooks to this workspace's URLs and registers it. Retrying the same `request_id` never buys twice; if registration fails, cleanup is persisted and retried. A timeout may mean the carrier already bought the number: keep the original request ID and inspect `GET /api/v1/numbers/purchases/{id}`. The worker reconciles inventory using the request-specific carrier label and never repeats the purchase POST. An unresolved request continues to reserve capacity. Purchases are billable at your carrier and capped per workspace by `VISICONVERT_PURCHASE_LIMIT` (default 25).
- `POST /api/v1/numbers/{id}/release` starts a hold of `VISICONVERT_RELEASE_HOLD_DAYS` (default 45). The number keeps forwarding calls but is disabled in its website pool; `.../restore` cancels the hold only before carrier deletion starts. Once deletion may have started, restoration is rejected even if the carrier response is uncertain. Website fallback references must be replaced before release; a held number cannot become a fallback. After the hold, the engine releases the number at the carrier. Its call history is kept.

API keys need the separate `numbers:purchase` permission. Hosted workspaces can instead let VisiConvert Cloud provision a dedicated SignalWire project; that connection is marked managed and cannot be edited or disconnected by the owner. New managed purchases are currently blocked by a separate Rails eligibility check until usage billing is implemented. BYOC purchases remain available and are charged by the customer’s carrier.

## Protocol and verification

Only form-encoded Compatibility callbacks are accepted. Signatures use the project's signing key, canonical public URL and sorted form fields (HMAC-SHA1/base64). `X-SignalWire-Signature` and Compatibility's `X-Twilio-Signature` are accepted; conflicting/duplicate signature headers and duplicate form fields are rejected. Account ID and registered number provider must match the workspace connection. Call IDs are provider-namespaced; receipts remain workspace-scoped. This endpoint does not accept SWML JSON webhook signatures.

Tests cover simulated provider verification, ownership, encryption separation, credential rotation, callback authorization, tenant isolation, retries, call ordering, and UI setup. A live carrier call is a separate release acceptance check; simulations cannot establish production carrier readiness.

References: [account retrieval](https://signalwire.com/docs/compatibility-api/rest/accounts/get-account), [number inventory](https://signalwire.com/docs/compatibility-api/rest/incoming-phone-numbers/list-incoming-phone-numbers), [webhook verification](https://signalwire.com/docs/compatibility-api/guides/webhooks), [cXML Dial](https://signalwire.com/docs/compatibility-api/cxml/reference/voice/dial).

## Purchase recovery and upgrades

Purchase status is workspace-scoped and returns no provider credentials. States are
`pending` (carrier outcome or registration unresolved), `registered`, `cleanup`
(carrier deletion must be retried), `failed` (definitively rejected or cleaned up),
and `review` (legacy request lacking recovery evidence). Background recovery runs
once per minute. Missing inventory stays pending: it is not proof that a timed-out
purchase failed. The original payload, project and carrier identifier are retained;
changing the forwarding destination under an existing request ID is rejected.

Unresolved purchases block disconnecting/replacing their project, as well as manual
registration of the same phone. Token rotation within that project is still allowed.
Do not manually delete receipts or reset them to failed without reconciling carrier
ownership and billing. Migration 0015 puts pre-existing pending/failed attempts into
`review`, because the previous implementation did not retain enough carrier evidence.
Check those against SignalWire before clearing them. This release does not invent
proof for purchases made by an older engine.

Deploy Rails and the engine together: the gateway must expose the service-authenticated
`/internal/managed-number-access` check to the engine. Stop all old engine processes
before applying migration 0015 and starting this release; old workers do not implement
the new recovery protocol. Ordinary subscription access does not enable managed
carrier spending. Usage metering, credit reservations and invoicing remain separate
Rails work; no usage prices or included credit are promised by this release.

### Managed metering and reservation protocol

Managed purchases remain gated. The engine now supports a service-only quantity report
at `POST /internal/cloud/workspaces/{workspace}/usage`, binding workspace, project and
period. It reconciles the complete number inventory and verifies completed forwarding
legs against their inbound parent using SignalWire's call records. Missing pages,
unresolved purchases, foreign records and unexplained inventory fail the report.
Prices, minute rounding, prorated number fees and credits are calculated by Rails.

Before a managed carrier purchase, the engine records intent and obtains a durable Rails
reservation through `/internal/managed-number-access`. A matching receipt is stored
before the carrier POST. Terminal results retry through an outbox; uncertain results
retain their hold and are recovered by request-specific carrier evidence. The protocol
never retries a carrier purchase merely because its response was lost. BYOC bypasses
platform billing reservations and keeps its existing lifecycle.

Migration 0016 adds reservation identities and settlement receipts. Existing unresolved
managed attempts enter review. Deploy the matching Rails protocol/migration first. This
slice does not enable purchases or implement call spend caps, final cancellation settlement,
or dunning. Real carrier verification is still required before enabling hosted spending.


### Purchase recovery and spend limits

Purchase intents record `prepared`, `reserving`, `reserved`, or `carrier` before
crossing each external boundary. `legacy` means an older binary created the
intent and its carrier outcome cannot be inferred from the new phases.

- Known routing conflicts are rejected before reserving budget or buying a number.
  Registration checks run again to cover concurrent routing changes.
- A definite rejection of the original Rails reservation request ends the attempt
  as `failed`. Retrying its request ID cannot reserve or buy again; after correcting
  billing, explicitly start a new purchase with a new request ID.
- Recovery cancels interrupted attempts that never started a carrier request.
  Held reservations are released through the durable settlement outbox. A late
  response cannot restart a canceled purchase.
- If a reservation response is lost, the purchase fails without buying a number,
  and `billing_reconciliation_pending` stays true until the hold can be looked up
  and released. Failed lookups are **not** proof that no hold exists. These failed
  pre-carrier attempts do not block usage metering, but unresolved billing receipts
  still prevent switching/deleting the carrier connection. Investigate prolonged
  lookup failures with the exact workspace/project/request ID in Rails; never
  erase the intent or release budget solely because inventory is empty.
- Once a carrier request may have started, recovery uses the original purchase
  marker and does not repeat the POST. An unmatched outcome remains unresolved,
  preserving its budget and capacity. Old `legacy` intents keep this conservative
  behavior; the migration does not label them safe to cancel.

`VISICONVERT_PURCHASE_ATTEMPT_LIMIT` defaults to **25 carrier purchase attempts per
workspace per rolling hour**. Failed purchases and cleanup still count. This is
separate from `VISICONVERT_PURCHASE_LIMIT`, which caps live and unresolved numbers.
Both limits allow successful requests to return their existing receipt. A value
of zero blocks new attempts. Raising this limit increases potential carrier costs.

The worker reconciles purchases and billing receipts every minute. Operators can
run `convert-server reconcile-number-purchases` with the deployed engine's normal
private environment to run one bounded pass across tenants without SQL edits.
It never starts a new purchase or releases ordinary live/held numbers. It may
complete a previously recorded cleanup deletion and settle known billing holds.
The command respects the worker's one-minute retry interval and prints remaining
purchase/billing-obligation counts; a completed pass does not mean all obligations
are resolved. Keep the original request IDs and inspect their receipts/logs.

Apply migration 0017 before starting this engine. During rollout, stop old purchase
writers before enabling new traffic: older binaries do not enforce the new phases
or attempt cap. The default phase remains `legacy` so requests written by an older
binary are never automatically treated as unstarted.
