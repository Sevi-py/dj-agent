use super::*;

fn fixture() -> (Vec<Wish>, Vec<Value>, Plan) {
    let wishes = ["far", "near", "near"]
        .iter()
        .enumerate()
        .map(|(i, track)| Wish {
            id: i as u64 + 1,
            text: format!("Play {track}"),
            track: Some((*track).into()),
            at: Instant::now(),
        })
        .collect();
    let tracks = vec![
        json!({"track_id":"near","bpm":160}),
        json!({"track_id":"far","bpm":110}),
    ];
    let plan = serde_json::from_value(json!({
        "groups":[
            {"track":"near","ids":[3,2],"slot":1,"idea":"Double the 80 BPM groove"},
            {"track":"far","ids":[1],"slot":4,"idea":"Bridge via two songs"}
        ],"declined":[]
    }))
    .unwrap();
    (wishes, tracks, plan)
}

#[test]
fn accepts_merged_votes_ahead_of_older_wishes_with_room_for_bridges() {
    let (wishes, tracks, mut plan) = fixture();
    validate(&plan, &wishes, &tracks).unwrap();
    let mut split = plan.groups[0].clone();
    split.ids = vec![plan.groups[0].ids.pop().unwrap()];
    split.slot = 2;
    plan.groups.insert(1, split);
    assert!(validate(&plan, &wishes, &tracks).is_err());
}

#[test]
fn rejects_lost_or_duplicated_votes_and_invented_or_swapped_songs() {
    let (wishes, tracks, mut plan) = fixture();
    for ids in [vec![2], vec![2, 2], vec![2, 4]] {
        plan.groups[0].ids = ids;
        assert!(validate(&plan, &wishes, &tracks).is_err());
    }
    plan.groups[0].ids = vec![2, 3];
    plan.groups[1].slot = 1;
    assert!(validate(&plan, &wishes, &tracks).is_err());
    plan.groups[1].slot = 2;
    plan.groups[1].track = "invented".into();
    assert!(validate(&plan, &wishes, &tracks).is_err());
    plan.groups[1].track = "near".into();
    plan.groups[0].track = "far".into();
    assert!(validate(&plan, &wishes, &tracks).is_err());
}

#[test]
fn playing_or_dismissing_a_group_retires_all_its_votes_and_invalidates_old_plans() {
    let (wishes, _, plan) = fixture();
    let agent = Agent::new(tokio::sync::broadcast::channel(16).0);
    {
        let mut i = agent.inner.lock();
        let r = &mut i.requests;
        r.station.wishes = wishes;
        r.station.groups = plan.groups;
        r.waiting = r
            .station
            .groups
            .iter()
            .enumerate()
            .map(|(n, g)| SongRequest {
                id: n as u64 + 10,
                track_id: g.track.clone(),
                title: g.track.clone(),
                artist: None,
                from: None,
                note: None,
                planned: false,
            })
            .collect();
        assert!(r.fulfil("near"));
        assert!(!r.fulfil("near"));
        assert_eq!(r.station.wishes.len(), 1);
        assert_eq!(r.station.wishes[0].id, 1);
        assert_eq!(r.station.revision, 1);
    }
    assert!(agent.dismiss_request(11).requests.is_empty());
    let inner = agent.inner.lock();
    assert!(inner.requests.station.wishes.is_empty());
    assert!(inner.requests.station.groups.is_empty());
    assert_eq!(inner.requests.station.revision, 2);
}
