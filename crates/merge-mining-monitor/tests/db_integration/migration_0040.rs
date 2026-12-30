//! Migration 0040: revoking the shared Elastos reward address
//! `EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6` -> `braiins-pool` mapping.

use anyhow::Result;
use mmm_bitcoin_core::ConfiguredParentClassifier;
use mmm_capture::source_registry::ELASTOS_SOURCE_CODE;
use mmm_producers::chains::elastos::ElastosCaptureContext;
use mmm_producers::{ReclassifyPoolsConfig, run_reclassify_pools};
use mmm_read_model::drain_relationship_refresh_queue;
use mmm_store::get_source_id;
use serde_json::json;
use tokio_postgres::Client;
use tokio_postgres::types::Json;

use crate::support::db::{apply_migration_paths, new_test_db_before, teardown_test_db};
use crate::support::seed::{
    EventSeed, hash_bytes, header_bytes, insert_event, insert_pool, insert_pool_identity,
};

const UNMAPPED_ADDRESS: &str = "EexDsiXag2rH4f7VTPNziYdGJdcxCnvGW6";
const UNRELATED_ADDRESS: &str = "EXm7Gqs1bS4ddry8EUrN7KZHF7oax79upR";
const F2POOL_MINERINFO: &str = "🐟";
const SAMPLE_TIME: i64 = 1_793_400_000;

struct SeedIds {
    braiins: i64,
    luxor: i64,
    f2pool: i64,
    parent1: Vec<u8>,
    parent2: Vec<u8>,
    orphan_parent: Vec<u8>,
    event1: i64,
    event2: i64,
    event3: i64,
    revoked_event: i64,
    blockless_event: i64,
    near1: i64,
    near2: i64,
    child_only_obs: i64,
}

struct ElastosEventSpec<'a> {
    elastos: i64,
    child_height: i32,
    child_tag: u32,
    parent: &'a [u8],
    prev: &'a [u8],
    btc_height: i32,
    parent_time: i64,
    identity_ids: &'a [i64],
    child_pool_id: Option<i64>,
}

struct ChildAttrSpec<'a> {
    event_id: i64,
    namespace: &'a str,
    match_kind: &'a str,
    matched_value: &'a str,
    pool_id: i64,
    pool_identity_id: i64,
    details: serde_json::Value,
}

struct SeedContext {
    elastos: i64,
    braiins: i64,
    f2pool: i64,
    shared_pi: i64,
    shared_cmi: i64,
    unrelated_pi: i64,
    unrelated_cmi: i64,
    f2pool_mi_pi: i64,
    f2pool_mi_cmi: i64,
}

fn sample_reward_details() -> serde_json::Value {
    json!({
        "address_source": "elastos_getblockbyheight_tx_vout",
        "identity_authority": "elastos_rpc_decoded_unverified_by_auxpow",
        "output_indexes": [1],
        "reserved_prefixes_excluded": ["CRASSETS", "STAKEREWARD"],
    })
}

async fn seed_block(
    client: &Client,
    hash: &[u8],
    prev: &[u8],
    height: i32,
    pool_id: i64,
) -> Result<()> {
    let hdr = header_bytes(&[u8::try_from(height & 0xff)?; 32], prev);
    client
        .execute(
            "INSERT INTO block ( \
                btc_header_hash, btc_prev_header_hash, btc_height, btc_height_source, \
                kind, btc_header_bytes, btc_header_time, bitcoin_miner_pool_id, \
                total_attestations, distinct_sources, auxpow_chain_count, \
                core_attested, pow_validated, created_at, updated_at \
             ) VALUES ($1, $2, $3, 'bitcoin-core', 'canonical', $4, $5, $6, 1, 2, 1, TRUE, TRUE, 1, 1)",
            &[&hash, &prev, &height, &hdr, &SAMPLE_TIME, &pool_id],
        )
        .await?;
    Ok(())
}

async fn insert_child_miner_identity(
    client: &Client,
    namespace: &str,
    identifier: &str,
) -> Result<i64> {
    let row = client
        .query_one(
            "INSERT INTO child_miner_identity (namespace, identifier) \
             VALUES ($1, $2) \
             ON CONFLICT (namespace, identifier) DO UPDATE SET identifier = EXCLUDED.identifier \
             RETURNING id",
            &[&namespace, &identifier],
        )
        .await?;
    Ok(row.get(0))
}

async fn insert_elastos_near(
    client: &Client,
    elastos: i64,
    child_height: i32,
    tag: u8,
    prev: &[u8],
    identity_ids: &[i64],
    child_pool_id: Option<i64>,
) -> Result<i64> {
    let row = client
        .query_one(
            "INSERT INTO child_block_observation ( \
                source_id, child_height, child_block_hash, observation_kind, \
                btc_parent_header_hash, btc_parent_header_bytes, btc_parent_header_time, \
                child_identity_ids, child_pool_id, recorded_at \
             ) VALUES ($1, $2, $3, 'near', $4, $5, $6, $7, $8, 1) \
             RETURNING id",
            &[
                &elastos,
                &child_height,
                &hash_bytes(u32::from(tag) + 0x10),
                &hash_bytes(u32::from(tag)),
                &header_bytes(&[tag; 32], prev),
                &(SAMPLE_TIME + i64::from(tag)),
                &identity_ids,
                &child_pool_id,
            ],
        )
        .await?;
    Ok(row.get(0))
}

async fn insert_elastos_unverified_parent(
    client: &Client,
    elastos: i64,
    child_height: i32,
    tag: u32,
    identity_ids: &[i64],
    child_pool_id: Option<i64>,
) -> Result<i64> {
    let row = client
        .query_one(
            "INSERT INTO child_block_observation ( \
                source_id, child_height, child_block_hash, observation_kind, \
                child_identity_ids, child_pool_id, recorded_at \
             ) VALUES ($1, $2, $3, 'unverified_parent', $4, $5, 1) \
             RETURNING id",
            &[
                &elastos,
                &child_height,
                &hash_bytes(tag),
                &identity_ids,
                &child_pool_id,
            ],
        )
        .await?;
    Ok(row.get(0))
}

async fn seed_elastos_event(client: &Client, spec: &ElastosEventSpec<'_>) -> Result<i64> {
    let event_id = insert_event(
        client,
        EventSeed {
            source_id: spec.elastos,
            child_height: spec.child_height,
            child_hash: hash_bytes(spec.child_tag),
            parent_hash: spec.parent.to_vec(),
            prev_hash: spec.prev.to_vec(),
            parent_time: spec.parent_time,
            kind: "canonical",
            pow_validates_btc_target: true,
            btc_height: Some(spec.btc_height),
            pool_id: None,
        },
    )
    .await?;
    client
        .execute(
            "UPDATE child_block_observation SET child_identity_ids = $1, child_pool_id = $2 \
              WHERE id = (SELECT observation_id FROM merge_mining_event WHERE id = $3)",
            &[&spec.identity_ids, &spec.child_pool_id, &event_id],
        )
        .await?;
    Ok(event_id)
}

async fn insert_child_attr(client: &Client, spec: &ChildAttrSpec<'_>) -> Result<()> {
    client
        .execute(
            "INSERT INTO event_pool_attribution ( \
                event_id, side, namespace, match_kind, matched_value, \
                pool_id, pool_identity_id, source, confidence, details, \
                first_seen_at, last_seen_at \
             ) VALUES ($1, 'child_block', $2, $3, $4, $5, $6, \
                       'child_payout_registry', 'medium', $7, 1, 1)",
            &[
                &spec.event_id,
                &spec.namespace,
                &spec.match_kind,
                &spec.matched_value,
                &spec.pool_id,
                &spec.pool_identity_id,
                &Json(&spec.details),
            ],
        )
        .await?;
    Ok(())
}

async fn seed_mixed_luxor_event(
    client: &Client,
    ctx: &SeedContext,
    luxor: i64,
) -> Result<(Vec<u8>, i64)> {
    let prev0 = hash_bytes(0x10);
    let parent1 = hash_bytes(0x11);
    seed_block(client, &parent1, &prev0, 973_761, luxor).await?;
    let event1 = seed_elastos_event(
        client,
        &ElastosEventSpec {
            elastos: ctx.elastos,
            child_height: 2_326_001,
            child_tag: 0x21,
            parent: &parent1,
            prev: &prev0,
            btc_height: 973_761,
            parent_time: SAMPLE_TIME,
            identity_ids: &[ctx.shared_cmi],
            child_pool_id: Some(ctx.braiins),
        },
    )
    .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: event1,
            namespace: "elastos_reward_address",
            match_kind: "reward_address",
            matched_value: UNMAPPED_ADDRESS,
            pool_id: ctx.braiins,
            pool_identity_id: ctx.shared_pi,
            details: sample_reward_details(),
        },
    )
    .await?;
    client
        .execute(
            "INSERT INTO relationship_summary \
                (btc_header_hash, btc_header_time, btc_height, mixed, pool_ids) \
             VALUES ($1, $2, 973761, TRUE, $3)",
            &[&parent1, &SAMPLE_TIME, &vec![luxor, ctx.braiins]],
        )
        .await?;
    Ok((parent1, event1))
}

async fn seed_f2pool_and_unrelated_events(
    client: &Client,
    ctx: &SeedContext,
    parent1: &[u8],
) -> Result<(Vec<u8>, i64, i64)> {
    let parent2 = hash_bytes(0x12);
    seed_block(client, &parent2, parent1, 973_762, ctx.f2pool).await?;
    let event2 = seed_elastos_event(
        client,
        &ElastosEventSpec {
            elastos: ctx.elastos,
            child_height: 2_326_002,
            child_tag: 0x22,
            parent: &parent2,
            prev: parent1,
            btc_height: 973_762,
            parent_time: SAMPLE_TIME + 600,
            identity_ids: &[ctx.shared_cmi, ctx.f2pool_mi_cmi],
            child_pool_id: None,
        },
    )
    .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: event2,
            namespace: "elastos_reward_address",
            match_kind: "reward_address",
            matched_value: UNMAPPED_ADDRESS,
            pool_id: ctx.braiins,
            pool_identity_id: ctx.shared_pi,
            details: sample_reward_details(),
        },
    )
    .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: event2,
            namespace: "elastos_minerinfo",
            match_kind: "minerinfo",
            matched_value: F2POOL_MINERINFO,
            pool_id: ctx.f2pool,
            pool_identity_id: ctx.f2pool_mi_pi,
            details: json!({"source_fields": ["minerinfo"]}),
        },
    )
    .await?;

    let parent3 = hash_bytes(0x15);
    seed_block(client, &parent3, &parent2, 973_763, ctx.f2pool).await?;
    let event3 = seed_elastos_event(
        client,
        &ElastosEventSpec {
            elastos: ctx.elastos,
            child_height: 2_326_005,
            child_tag: 0x25,
            parent: &parent3,
            prev: &parent2,
            btc_height: 973_763,
            parent_time: SAMPLE_TIME + 1_200,
            identity_ids: &[ctx.unrelated_cmi],
            child_pool_id: Some(ctx.f2pool),
        },
    )
    .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: event3,
            namespace: "elastos_reward_address",
            match_kind: "reward_address",
            matched_value: UNRELATED_ADDRESS,
            pool_id: ctx.f2pool,
            pool_identity_id: ctx.unrelated_pi,
            details: sample_reward_details(),
        },
    )
    .await?;
    Ok((parent2, event2, event3))
}

async fn seed_edge_case_events(
    client: &Client,
    ctx: &SeedContext,
    parent2: &[u8],
) -> Result<(Vec<u8>, i64, i64)> {
    // Revoked event carrying the unmapped address (must also reset so pool_identity delete works).
    let revoked_event = seed_elastos_event(
        client,
        &ElastosEventSpec {
            elastos: ctx.elastos,
            child_height: 2_326_006,
            child_tag: 0x26,
            parent: parent2,
            prev: &hash_bytes(0x11),
            btc_height: 973_762,
            parent_time: SAMPLE_TIME + 600,
            identity_ids: &[ctx.shared_cmi],
            child_pool_id: Some(ctx.braiins),
        },
    )
    .await?;
    client
        .execute(
            "UPDATE merge_mining_event SET revoked_at = 2, revocation_reason = 'test' WHERE id = $1",
            &[&revoked_event],
        )
        .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: revoked_event,
            namespace: "elastos_reward_address",
            match_kind: "reward_address",
            matched_value: UNMAPPED_ADDRESS,
            pool_id: ctx.braiins,
            pool_identity_id: ctx.shared_pi,
            details: sample_reward_details(),
        },
    )
    .await?;

    // Event whose parent has no `block` row: attribution resets, parent must NOT be queued.
    let orphan_parent = hash_bytes(0x19);
    let blockless_event = seed_elastos_event(
        client,
        &ElastosEventSpec {
            elastos: ctx.elastos,
            child_height: 2_326_007,
            child_tag: 0x27,
            parent: &orphan_parent,
            prev: parent2,
            btc_height: 973_764,
            parent_time: SAMPLE_TIME + 1_800,
            identity_ids: &[ctx.shared_cmi],
            child_pool_id: Some(ctx.braiins),
        },
    )
    .await?;
    insert_child_attr(
        client,
        &ChildAttrSpec {
            event_id: blockless_event,
            namespace: "elastos_reward_address",
            match_kind: "reward_address",
            matched_value: UNMAPPED_ADDRESS,
            pool_id: ctx.braiins,
            pool_identity_id: ctx.shared_pi,
            details: sample_reward_details(),
        },
    )
    .await?;
    Ok((orphan_parent, revoked_event, blockless_event))
}

async fn seed_pre_0040_state(client: &Client) -> Result<SeedIds> {
    let braiins = insert_pool(client, "braiins-pool", "Braiins Pool").await?;
    let luxor = insert_pool(client, "luxor", "Luxor").await?;
    let f2pool = insert_pool(client, "f2pool", "F2Pool").await?;
    let elastos = get_source_id(client, ELASTOS_SOURCE_CODE).await?;

    let ctx = SeedContext {
        elastos,
        braiins,
        f2pool,
        shared_pi: insert_pool_identity(
            client,
            braiins,
            "elastos_reward_address",
            UNMAPPED_ADDRESS,
        )
        .await?,
        unrelated_pi: insert_pool_identity(
            client,
            f2pool,
            "elastos_reward_address",
            UNRELATED_ADDRESS,
        )
        .await?,
        f2pool_mi_pi: insert_pool_identity(client, f2pool, "elastos_minerinfo", F2POOL_MINERINFO)
            .await?,
        shared_cmi: insert_child_miner_identity(client, "elastos_reward_address", UNMAPPED_ADDRESS)
            .await?,
        unrelated_cmi: insert_child_miner_identity(
            client,
            "elastos_reward_address",
            UNRELATED_ADDRESS,
        )
        .await?,
        f2pool_mi_cmi: insert_child_miner_identity(client, "elastos_minerinfo", F2POOL_MINERINFO)
            .await?,
    };

    let (parent1, event1) = seed_mixed_luxor_event(client, &ctx, luxor).await?;
    let (parent2, event2, event3) =
        seed_f2pool_and_unrelated_events(client, &ctx, &parent1).await?;
    let (orphan_parent, revoked_event, blockless_event) =
        seed_edge_case_events(client, &ctx, &parent2).await?;

    let near1 = insert_elastos_near(
        client,
        elastos,
        2_326_003,
        0x13,
        &parent2,
        &[ctx.shared_cmi],
        Some(braiins),
    )
    .await?;
    let near2 = insert_elastos_near(
        client,
        elastos,
        2_326_004,
        0x14,
        &parent2,
        &[ctx.shared_cmi, ctx.f2pool_mi_cmi],
        None,
    )
    .await?;
    let child_only_obs = insert_elastos_unverified_parent(
        client,
        elastos,
        2_326_008,
        0x28,
        &[ctx.shared_cmi],
        Some(braiins),
    )
    .await?;

    Ok(SeedIds {
        braiins,
        luxor,
        f2pool,
        parent1,
        parent2,
        orphan_parent,
        event1,
        event2,
        event3,
        revoked_event,
        blockless_event,
        near1,
        near2,
        child_only_obs,
    })
}

async fn assert_attributions_and_observations(client: &Client, ids: &SeedIds) -> Result<()> {
    let identity_left: i64 = client
        .query_one(
            "SELECT count(*) FROM pool_identity \
              WHERE namespace = 'elastos_reward_address' AND identifier = $1",
            &[&UNMAPPED_ADDRESS],
        )
        .await?
        .get(0);
    assert_eq!(identity_left, 0, "shared Elastos pool_identity row deleted");

    // Verify full live-capture parity on reset event_pool_attribution rows.
    for (label, event_id) in [
        ("active", ids.event1),
        ("revoked", ids.revoked_event),
        ("blockless", ids.blockless_event),
    ] {
        let row = client
            .query_one(
                "SELECT pool_id, pool_identity_id, source, match_kind, confidence, details \
                   FROM event_pool_attribution \
                  WHERE event_id = $1 AND namespace = 'elastos_reward_address'",
                &[&event_id],
            )
            .await?;
        let pool_id: Option<i64> = row.get(0);
        let pool_identity_id: Option<i64> = row.get(1);
        let source: String = row.get(2);
        let match_kind: String = row.get(3);
        let confidence: String = row.get(4);
        let details: Json<serde_json::Value> = row.get(5);
        assert_eq!(
            (pool_id, pool_identity_id, source, match_kind, confidence),
            (
                None,
                None,
                "elastos_rpc_reward_address".to_owned(),
                "reward_address".to_owned(),
                "medium".to_owned(),
            ),
            "{label} event_pool_attribution matches unmapped live capture"
        );
        assert_eq!(details.0, sample_reward_details(), "{label} details intact");
    }

    for (label, event_id, expected) in [
        ("event1 sole-address", ids.event1, None),
        ("event2 remaining minerinfo", ids.event2, Some(ids.f2pool)),
        ("revoked event", ids.revoked_event, None),
        ("blockless event", ids.blockless_event, None),
    ] {
        let pool: Option<i64> = client
            .query_one(
                "SELECT o.child_pool_id FROM merge_mining_event e \
                   JOIN child_block_observation o ON o.id = e.observation_id \
                  WHERE e.id = $1",
                &[&event_id],
            )
            .await?
            .get(0);
        assert_eq!(pool, expected, "{label} observation child_pool_id");
    }

    for (label, obs_id, expected) in [
        ("near1 sole-address", ids.near1, None),
        ("near2 remaining minerinfo", ids.near2, Some(ids.f2pool)),
        ("unverified_parent child-only", ids.child_only_obs, None),
    ] {
        let pool: Option<i64> = client
            .query_one(
                "SELECT child_pool_id FROM child_block_observation WHERE id = $1",
                &[&obs_id],
            )
            .await?
            .get(0);
        assert_eq!(pool, expected, "{label} observation child_pool_id");
    }

    let unrelated_left: (Option<i64>, String) = client
        .query_one(
            "SELECT pool_id, source FROM event_pool_attribution \
              WHERE event_id = $1 AND namespace = 'elastos_reward_address'",
            &[&ids.event3],
        )
        .await
        .map(|r| (r.get(0), r.get(1)))?;
    assert_eq!(
        unrelated_left,
        (Some(ids.f2pool), "child_payout_registry".to_owned()),
        "unrelated Elastos reward address attribution remains intact"
    );
    Ok(())
}

async fn assert_queue_and_summaries(client: &mut Client, ids: &SeedIds) -> Result<()> {
    let queued_hashes: Vec<Vec<u8>> = client
        .query(
            "SELECT btc_header_hash FROM relationship_refresh_queue ORDER BY id",
            &[],
        )
        .await?
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        queued_hashes.len(),
        2,
        "only parents with block rows queued"
    );
    assert!(queued_hashes.contains(&ids.parent1));
    assert!(queued_hashes.contains(&ids.parent2));
    assert!(
        !queued_hashes.contains(&ids.orphan_parent),
        "blockless parent must not be queued"
    );

    drain_relationship_refresh_queue(client, 100, 10).await?;
    let summary1: (bool, Vec<i64>) = client
        .query_one(
            "SELECT mixed, pool_ids FROM relationship_summary WHERE btc_header_hash = $1",
            &[&ids.parent1],
        )
        .await
        .map(|r| (r.get(0), r.get(1)))?;
    assert_eq!(
        summary1,
        (false, vec![ids.luxor]),
        "Luxor parent no longer falsely flagged mixed with Braiins ({})",
        ids.braiins
    );

    let summary2: (bool, Vec<i64>) = client
        .query_one(
            "SELECT mixed, pool_ids FROM relationship_summary WHERE btc_header_hash = $1",
            &[&ids.parent2],
        )
        .await
        .map(|r| (r.get(0), r.get(1)))?;
    assert_eq!(
        summary2,
        (false, vec![ids.f2pool]),
        "F2Pool parent keeps single-pool relationship summary from remaining minerinfo"
    );
    Ok(())
}

#[tokio::test]
async fn migration_0040_unmaps_shared_elastos_reward_address_and_refreshes_relationships()
-> Result<()> {
    let (mut client, schema, remaining) = new_test_db_before("0040").await?;
    let result = async {
        let ids = seed_pre_0040_state(&client).await?;
        let migration_0040 = remaining
            .iter()
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("0040_"))
            })
            .expect("migration 0040 file present")
            .clone();
        apply_migration_paths(&client, &schema, remaining).await?;
        assert_attributions_and_observations(&client, &ids).await?;
        assert_queue_and_summaries(&mut client, &ids).await?;

        // Re-running migration 0040 SQL must be an idempotent no-op.
        let sql = std::fs::read_to_string(&migration_0040)?;
        client
            .batch_execute(&format!("SET search_path TO {schema}, public; {sql}"))
            .await?;
        let re_queued: i64 = client
            .query_one("SELECT count(*) FROM relationship_refresh_queue", &[])
            .await?
            .get(0);
        assert_eq!(re_queued, 0, "idempotent replay queues no extra refreshes");
        assert_attributions_and_observations(&client, &ids).await?;

        // Starting the new Elastos capture context and running reclassify-pools
        // must keep the shared wallet absent from pool_identity and unresolved.
        let _ctx = ElastosCaptureContext::new_with_classifier(
            &client,
            ConfiguredParentClassifier::Disabled,
        )
        .await?;
        let stats = run_reclassify_pools(&mut client, ReclassifyPoolsConfig::default()).await?;
        assert_eq!(
            stats.elastos_identity_updates, 0,
            "reclassify-pools must not re-map the unmapped shared Elastos wallet"
        );
        assert_attributions_and_observations(&client, &ids).await?;
        Ok(())
    }
    .await;
    teardown_test_db(&client, &schema, result).await
}
