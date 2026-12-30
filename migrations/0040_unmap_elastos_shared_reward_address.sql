-- 0040_unmap_elastos_shared_reward_address.sql
--
-- Revokes the misattributed Elastos child reward address
-- `EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6` -> `braiins-pool` mapping.
--
-- Originally seeded on 2026-06-24 with `web_verification: "insufficient"` from
-- 28 Braiins Pool blocks and 1 RedRock Pool block, the address disappeared from
-- Braiins Pool after 2026-06-30 (BTC 956,019) when Braiins stopped mining on
-- AntPool-linked templates and later reappeared across Luxor and BTC.com blocks
-- starting 2026-10-30 (BTC 973,761). That multi-pool handoff identifies it as a
-- shared operator/proxy wallet rather than a Braiins-owned reward address.
--
-- Rollout requirement (stop / migrate / start):
--   ALL database writers must be stopped before running this migration (every
--   chain poller, the Bitcoin Core follower, backfills, imports, and repair
--   commands such as `reclassify-pools`), because the shared tables locked
--   below are written by all producers. Start ONLY the new binary (without
--   `EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6` in its embedded Elastos reward-address
--   registry) afterward. Leaving a running `poll-elastos` alive across `0040`
--   allows its startup-cached identity map to silently rewrite
--   `child_pool_id = braiins-pool` on near observations and fail FK checks on
--   evidence captures; starting an older binary re-inserts the `pool_identity`
--   row permanently because child-identity seeding only inserts missing rows.
--   See `docs/operations.md` ("Elastos shared reward address unmap (0040)").
--
-- Timing note:
--   Step 4b scans `idx_cbo_source_height` for `auxpow:elastos` only. On the
--   full-history dev copy (~3M Elastos observations, while 9 pollers were
--   actively contending for disk I/O), the SELECT portion ran for >3 minutes;
--   with writers stopped (and on production, where live Elastos non-evidence
--   capture begins in mid-2026 while historical import holds evidence rows
--   only, so far fewer non-evidence observations exist), expect a much shorter
--   window.
--
-- Unmaps the identity cleanly and idempotently on existing databases:
--   1. Takes SHARE locks on the touched tables (`child_block_observation`
--      first, matching producer write order) to prevent a concurrent writer
--      from interleaving while the migration runs.
--   2. Queues every affected parent block in `relationship_refresh_queue`
--      before clearing attribution links (once `pool_identity` is removed,
--      identity-based queue expansion would no longer reach those headers).
--   3. Resets `event_pool_attribution` rows for this address (including revoked
--      events and parents without a `block` row) back to unresolved RPC-observed
--      rows (`source = 'elastos_rpc_reward_address'`, NULL pools).
--   4. Removes the `pool_identity` row so future Elastos captures leave it
--      unresolved.
--   5. Recomputes `child_block_observation.child_pool_id` for both affected
--      evidence observations (via `idx_event_pool_attr_namespace_value`) and
--      affected non-evidence observations (via a single-source index scan on
--      `idx_cbo_source_height` for `auxpow:elastos`, materialized before update).

-- All writers must be stopped (stop, migrate, start). The SHARE locks prevent
-- a forgotten writer from interleaving with the attribution reset and identity
-- delete; `child_block_observation` is locked first to match capture write order.
LOCK TABLE child_block_observation, merge_mining_event, event_pool_attribution,
           pool_identity
    IN SHARE MODE;

-- 1. Queue affected parent blocks for relationship_summary refresh.
INSERT INTO relationship_refresh_queue (btc_header_hash)
SELECT DISTINCT e.btc_parent_header_hash
  FROM event_pool_attribution a
  JOIN merge_mining_event e ON e.id = a.event_id
  JOIN block b ON b.btc_header_hash = e.btc_parent_header_hash
 WHERE a.side = 'child_block'
   AND a.namespace = 'elastos_reward_address'
   AND a.matched_value = 'EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6'
   AND (a.pool_id IS NOT NULL OR a.pool_identity_id IS NOT NULL);

-- 2. Reset mapped attribution rows to unresolved Elastos RPC observations.
UPDATE event_pool_attribution
   SET pool_id = NULL,
       pool_identity_id = NULL,
       source = 'elastos_rpc_reward_address'
 WHERE side = 'child_block'
   AND namespace = 'elastos_reward_address'
   AND matched_value = 'EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6'
   AND (
       pool_id IS NOT NULL
       OR pool_identity_id IS NOT NULL
       OR source <> 'elastos_rpc_reward_address'
   );

-- 3. Delete the pool_identity mapping.
DELETE FROM pool_identity
 WHERE namespace = 'elastos_reward_address'
   AND identifier = 'EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6';

-- 4a. Recompute child_pool_id for affected evidence observations from remaining
--     child_block attribution rows (same rule as sync_event_observation_attribution).
WITH affected_events AS (
    SELECT DISTINCT e.id AS event_id, e.observation_id
      FROM event_pool_attribution a
      JOIN merge_mining_event e ON e.id = a.event_id
     WHERE a.side = 'child_block'
       AND a.namespace = 'elastos_reward_address'
       AND a.matched_value = 'EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6'
),
recomputed AS (
    SELECT ae.observation_id,
           (
               SELECT CASE WHEN count(DISTINCT a.pool_id) = 1 THEN min(a.pool_id) END
                 FROM event_pool_attribution a
                WHERE a.event_id = ae.event_id
                  AND a.side = 'child_block'
                  AND a.pool_id IS NOT NULL
           ) AS child_pool_id
      FROM affected_events ae
)
UPDATE child_block_observation o
   SET child_pool_id = r.child_pool_id
  FROM recomputed r
 WHERE o.id = r.observation_id
   AND o.child_pool_id IS DISTINCT FROM r.child_pool_id;

-- 4b. Recompute child_pool_id for affected non-evidence (`near`, `not_merge_mined`,
--     `non_bitcoin_parent`, `unverified_parent`) Elastos observations whose
--     `child_identity_ids` include the unmapped address. Using a scalar subquery
--     for `source_id` lets the planner bind `idx_cbo_source_height` directly to
--     `auxpow:elastos`, and materializing `matched` avoids rescanning on update.
WITH target_cmi AS (
    SELECT id
      FROM child_miner_identity
     WHERE namespace = 'elastos_reward_address'
       AND identifier = 'EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6'
),
matched AS MATERIALIZED (
    SELECT o.id AS observation_id, o.child_identity_ids
      FROM child_block_observation o
      JOIN target_cmi tc ON tc.id = ANY (o.child_identity_ids)
     WHERE o.source_id = (SELECT id FROM source WHERE code = 'auxpow:elastos')
       AND o.observation_kind <> 'evidence'
),
recomputed AS (
    SELECT m.observation_id,
           (
               SELECT CASE WHEN count(DISTINCT pi.pool_id) = 1 THEN min(pi.pool_id) END
                 FROM unnest(m.child_identity_ids) AS cid(id)
                 JOIN child_miner_identity ci ON ci.id = cid.id
                 JOIN pool_identity pi
                   ON pi.namespace = ci.namespace
                  AND pi.identifier = ci.identifier
           ) AS child_pool_id
      FROM matched m
)
UPDATE child_block_observation o
   SET child_pool_id = r.child_pool_id
  FROM recomputed r
 WHERE o.id = r.observation_id
   AND o.child_pool_id IS DISTINCT FROM r.child_pool_id;
