#![cfg(feature = "db-integration")]

mod support;

#[path = "db_integration/auxpow_family.rs"]
mod auxpow_family;
#[path = "db_integration/bitcoin_core_header.rs"]
mod bitcoin_core_header;
#[path = "db_integration/body_invalid_catalogue.rs"]
mod body_invalid_catalogue;
#[path = "db_integration/child_displacement.rs"]
mod child_displacement;
#[path = "db_integration/core_recovery.rs"]
mod core_recovery;
#[path = "db_integration/elastos.rs"]
mod elastos;
#[path = "db_integration/event_identity.rs"]
mod event_identity;
#[path = "db_integration/event_pool_attribution.rs"]
mod event_pool_attribution;
#[path = "db_integration/fractal_reward.rs"]
mod fractal_reward;
#[path = "db_integration/hathor.rs"]
mod hathor;
#[path = "db_integration/hathor_reward_replay.rs"]
mod hathor_reward_replay;
#[path = "db_integration/historical_ingest.rs"]
mod historical_ingest;
#[path = "db_integration/known_stale.rs"]
mod known_stale;
#[path = "db_integration/migration_0034.rs"]
mod migration_0034;
#[path = "db_integration/migration_0040.rs"]
mod migration_0040;
#[path = "db_integration/mutation.rs"]
mod mutation;
#[path = "db_integration/orphan_classification.rs"]
mod orphan_classification;
#[path = "db_integration/poller.rs"]
mod poller;
#[path = "db_integration/protocol_commitments.rs"]
mod protocol_commitments;
#[path = "db_integration/reclassify_pools.rs"]
mod reclassify_pools;
#[path = "db_integration/reconcile_core.rs"]
mod reconcile_core;
#[path = "db_integration/reconcile_repair.rs"]
mod reconcile_repair;
#[path = "db_integration/relationship_summary.rs"]
mod relationship_summary;
#[path = "db_integration/rsk.rs"]
mod rsk;
#[path = "db_integration/rsk_miner_identities.rs"]
mod rsk_miner_identities;
#[path = "db_integration/source_health.rs"]
mod source_health;

#[path = "db_integration/core_recovery_cli.rs"]
mod core_recovery_cli;
