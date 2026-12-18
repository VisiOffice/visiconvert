-- Carrier-hosted call forwards that VisiConvert created and sets as a tracking number's
-- voice fallback URL, so calls still ring through if VisiConvert is unreachable.
-- One forward per destination per carrier account in a workspace, shared by numbers.
-- Only forwards recorded here are ever changed or deleted at the carrier.
CREATE TABLE carrier_fallbacks (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    provider text NOT NULL CHECK (provider IN ('signalwire', 'twilio')),
    -- SignalWire project ID or Twilio account SID that owns the forward.
    account text NOT NULL,
    destination text NOT NULL,
    -- Set once the carrier confirms creation. A row without it is an intent whose
    -- carrier outcome is unknown; recovery looks the forward up by its name.
    carrier_sid text,
    url text,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- Last picked for a number. Cleanup waits an hour after this, so a forward that is
    -- being set on a number right now is never deleted under it.
    last_used_at timestamptz NOT NULL DEFAULT now(),
    -- No longer used by any number: never reused. carrier_deleted_at is set once the
    -- carrier confirms deletion; until then deletion is retried.
    deleted_at timestamptz,
    carrier_deleted_at timestamptz,
    CHECK (carrier_deleted_at IS NULL OR deleted_at IS NOT NULL),
    CHECK ((carrier_sid IS NULL) = (url IS NULL)),
    UNIQUE (workspace_id, id)
);
CREATE UNIQUE INDEX carrier_fallbacks_live
    ON carrier_fallbacks(workspace_id, provider, account, destination) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX carrier_fallbacks_sid
    ON carrier_fallbacks(provider, account, carrier_sid) WHERE carrier_sid IS NOT NULL;

ALTER TABLE tracking_numbers
    -- The forward VisiConvert set (or is setting) as this number's voice fallback.
    -- A referenced forward is never deleted.
    ADD COLUMN fallback_id uuid,
    -- When the carrier confirmed the number uses fallback_id.
    ADD COLUMN fallback_set_at timestamptz,
    -- The carrier number had a fallback URL VisiConvert did not create; leave it alone.
    ADD COLUMN fallback_custom boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT tracking_numbers_fallback FOREIGN KEY (workspace_id, fallback_id)
        REFERENCES carrier_fallbacks(workspace_id, id);
CREATE INDEX tracking_numbers_fallback_id ON tracking_numbers(fallback_id)
    WHERE fallback_id IS NOT NULL;
