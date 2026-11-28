use super::*;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap()
}

fn loopback(station: &Station) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, station.port()))
}

#[test]
fn migrates_the_old_group_and_uses_the_current_computer_name() {
    let root = tempfile::tempdir().unwrap();
    let first = runtime();
    let (old_id, group) = first.block_on(async {
        let station = Station::start(root.path(), "旧电脑名".into(), 0, false)
            .await
            .unwrap();
        let group = station
            .create_group("保留的剪贴组".into(), String::new(), GroupMode::MainDevice)
            .await
            .unwrap();
        station
            .publish(
                group,
                station.store().text("旧组内容".into()).await.unwrap(),
            )
            .await
            .unwrap();
        let saved = station.read();
        let previous = &saved.groups[&group];
        write_config(
            &root.path().join("station.json"),
            &serde_json::json!({
                "identity": saved.identity,
                "group": previous.journal,
                "latest": previous.latest.as_ref().map(|publication| &publication.item),
                "auto_handoff": true,
                "staged": null,
                "delivery": null,
            }),
        )
        .unwrap();
        (station.snapshot().device.id, group)
    });
    drop(first);

    let second = runtime();
    second.block_on(async {
        let station = Station::start(root.path(), "新电脑名".into(), 0, false)
            .await
            .unwrap();
        let snapshot = station.snapshot();
        assert_eq!(snapshot.device.id, old_id);
        assert_eq!(snapshot.device.name, "新电脑名");
        assert_eq!(station.active_id(), Some(group));
        let view = snapshot.group.unwrap();
        assert_eq!(view.devices[0].name, "新电脑名");
        assert_eq!(view.mode, GroupMode::MainDevice);
        assert_eq!(snapshot.latest.unwrap().preview, "旧组内容");
        assert!(snapshot.auto_handoff);
        let read = station.read();
        assert_eq!(read.groups[&group].journal.founder.name, "旧电脑名");
        assert!(!read.groups[&group].admission.open);
        read.groups[&group].journal.verify(None).unwrap();
    });
}

#[test]
fn keeps_custom_device_name_until_reset_after_a_system_rename() {
    let root = tempfile::tempdir().unwrap();
    let first = runtime();
    let (device_id, group, journal) = first.block_on(async {
        let station = Station::start(root.path(), "旧电脑名".into(), 0, false)
            .await
            .unwrap();
        let group = station
            .create_group("教室".into(), String::new(), GroupMode::Free)
            .await
            .unwrap();
        let journal = station.read().groups[&group].journal.clone();
        station.rename_group(group, "新教室".into()).await.unwrap();
        station
            .set_device_name(Some("  讲台电脑  ".into()))
            .unwrap();
        assert!(station.set_device_name(Some(" ".into())).is_err());
        assert!(station.set_device_name(Some("教室\n前排".into())).is_err());
        assert!(station.set_device_name(Some("字".repeat(49))).is_err());
        let snapshot = station.snapshot();
        assert_eq!(snapshot.device.name, "讲台电脑");
        assert_eq!(snapshot.group.unwrap().devices[0].name, "讲台电脑");
        (snapshot.device.id, group, journal)
    });
    drop(first);

    let second = runtime();
    second.block_on(async {
        let station = Station::start(root.path(), "新电脑名".into(), 0, false)
            .await
            .unwrap();
        let snapshot = station.snapshot();
        assert_eq!(snapshot.device.id, device_id);
        assert_eq!(snapshot.system_device_name, "新电脑名");
        assert_eq!(snapshot.custom_device_name.as_deref(), Some("讲台电脑"));
        assert_eq!(snapshot.device.name, "讲台电脑");
        assert_eq!(station.active_id(), Some(group));
        let view = snapshot.group.unwrap();
        assert_eq!(view.mode, GroupMode::Free);
        assert_eq!(view.name, "新教室");
        assert_eq!(station.read().groups[&group].journal, journal);

        station.set_device_name(None).unwrap();
        let snapshot = station.snapshot();
        assert_eq!(snapshot.device.name, "新电脑名");
        assert_eq!(snapshot.group.unwrap().devices[0].name, "新电脑名");
        assert!(snapshot.custom_device_name.is_none());
    });
    drop(second);

    runtime().block_on(async {
        let station = Station::start(root.path(), "又一次改名".into(), 0, false)
            .await
            .unwrap();
        let snapshot = station.snapshot();
        assert_eq!(snapshot.device.id, device_id);
        assert_eq!(snapshot.device.name, "又一次改名");
        assert!(snapshot.custom_device_name.is_none());
        assert_eq!(station.read().groups[&group].journal, journal);
        journal.verify(None).unwrap();
    });
}

#[test]
fn restores_taken_and_published_copies_per_group_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let member_path = root.path().join("member");
    let first = runtime();
    let (received_group, published_group, received, published) = first.block_on(async {
        let host = Station::start(&root.path().join("host"), "Host".into(), 0, false)
            .await
            .unwrap();
        let member = Station::start(&member_path, "Member".into(), 0, false)
            .await
            .unwrap();
        let received_group = host
            .create_group("Files".into(), "code".into(), GroupMode::MainDevice)
            .await
            .unwrap();
        member
            .join_at("Files".into(), loopback(&host), "code".into())
            .await
            .unwrap();
        host.rename_group(received_group, "Saved files".into())
            .await
            .unwrap();
        let source = root.path().join("sample.bin");
        std::fs::write(&source, b"persistent file").unwrap();
        let item = host.store().files(vec![source]).await.unwrap();
        host.publish(received_group, item.clone()).await.unwrap();
        let received = member.fetch(received_group).await.unwrap();
        assert_eq!(received, item);

        let published_group = host
            .create_group("Text".into(), String::new(), GroupMode::Free)
            .await
            .unwrap();
        member
            .join_at("Text".into(), loopback(&host), String::new())
            .await
            .unwrap();
        member.select_group(published_group).unwrap();
        let published = member.store().text("persistent text".into()).await.unwrap();
        member
            .publish(published_group, published.clone())
            .await
            .unwrap();
        member.select_group(received_group).unwrap();
        (received_group, published_group, received, published)
    });
    drop(first);

    runtime().block_on(async {
        let member = Station::start(&member_path, "Member".into(), 0, false)
            .await
            .unwrap();
        let snapshot = member.snapshot();
        assert_eq!(member.active_id(), Some(received_group));
        assert_eq!(snapshot.group.unwrap().name, "Saved files");
        assert!(snapshot.latest_is_local && !snapshot.main_online);
        assert_eq!(snapshot.latest.as_ref(), Some(&received));
        assert_eq!(snapshot.latest_publisher.as_deref(), Some("Host"));
        assert_eq!(
            member.local_clipboard(received_group).await.unwrap(),
            received
        );
        let part = member.store().part_path(&received, 0).unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"persistent file");

        member.select_group(published_group).unwrap();
        let snapshot = member.snapshot();
        assert_eq!(snapshot.group.unwrap().mode, GroupMode::Free);
        assert!(snapshot.latest_is_local);
        assert_eq!(snapshot.latest_publisher.as_deref(), Some("本机"));
        assert_eq!(
            member.local_clipboard(published_group).await.unwrap(),
            published
        );
        assert!(member.local_clipboard(received_group).await.is_err());

        member.select_group(received_group).unwrap();
        std::fs::remove_file(part).unwrap();
        assert!(member.local_clipboard(received_group).await.is_err());
    });
}

#[test]
fn returning_member_discovers_successor_after_founder_goes_offline() {
    let root = tempfile::tempdir().unwrap();
    let original_runtime = runtime();
    let (original, group) = original_runtime.block_on(async {
        let station = Station::start(&root.path().join("original"), "Original".into(), 0, false)
            .await
            .unwrap();
        let group = station
            .create_group("Workgroup".into(), String::new(), GroupMode::MainDevice)
            .await
            .unwrap();
        let item = station
            .store()
            .text("kept through handoff".into())
            .await
            .unwrap();
        station.publish(group, item).await.unwrap();
        (station, group)
    });
    let returning_path = root.path().join("returning");
    let first_session = runtime();
    first_session.block_on(async {
        let follower = Station::start(&returning_path, "Returning".into(), 0, false)
            .await
            .unwrap();
        follower
            .join_at("Workgroup".into(), loopback(&original), String::new())
            .await
            .unwrap();
    });
    drop(first_session);

    let next_runtime = runtime();
    let next = next_runtime.block_on(async {
        let next = Station::start(&root.path().join("next"), "Successor".into(), 0, false)
            .await
            .unwrap();
        next.join_at("Workgroup".into(), loopback(&original), String::new())
            .await
            .unwrap();
        next.request_handoff(group).await.unwrap();
        original
            .resolve_handoff(group, original.snapshot().incoming[0].ticket, true)
            .await
            .unwrap();
        assert!(next.can_publish(group));
        next
    });
    drop(original_runtime);

    next_runtime.block_on(async {
        let follower = Station::start(&returning_path, "Returning".into(), 0, false)
            .await
            .unwrap();
        let successor = next.snapshot().device;
        assert!(!follower.read().groups[&group].journal.has(&successor.id));
        follower.local.lock().unwrap().discovered.insert(
            successor.id.clone(),
            Discovery {
                id: successor.id.clone(),
                name: successor.name,
                addresses: vec![loopback(&next)],
            },
        );
        follower.refresh().await;
        assert_eq!(follower.snapshot().group.unwrap().leader_id, successor.id);
        assert_eq!(
            follower.fetch(group).await.unwrap().preview,
            "kept through handoff"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discovered_group_direct_join_is_checked_against_current_policy() {
    let root = tempfile::tempdir().unwrap();
    let main = Station::start(&root.path().join("main"), "Main".into(), 0, false)
        .await
        .unwrap();
    let secondary = Station::start(&root.path().join("secondary"), "Secondary".into(), 0, false)
        .await
        .unwrap();
    let group = main
        .create_group("Nearby".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    let leader = main.snapshot().device;
    let candidate = NearbyGroup {
        id: group,
        name: "Nearby".into(),
        device: Discovery {
            id: leader.id.clone(),
            name: leader.name,
            addresses: vec![loopback(&main)],
        },
        code_required: false,
        mode: GroupMode::Free,
    };
    secondary
        .local
        .lock()
        .unwrap()
        .nearby_groups
        .insert("fixture".into(), candidate);
    assert_eq!(secondary.snapshot().nearby_groups.len(), 1);
    main.set_admission(group, false, String::new())
        .await
        .unwrap();
    assert!(
        secondary
            .join_nearby(group, leader.id.clone(), String::new())
            .await
            .is_err()
    );
    main.set_admission(group, true, String::new())
        .await
        .unwrap();
    assert_eq!(
        secondary
            .join_nearby(group, leader.id, String::new())
            .await
            .unwrap(),
        group
    );
    assert!(secondary.snapshot().nearby_groups.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_upload_cannot_replace_a_newer_publication_or_publish_after_removal() {
    let root = tempfile::tempdir().unwrap();
    let leader = Station::start(&root.path().join("host"), "Host".into(), 0, false)
        .await
        .unwrap();
    let member = Station::start(&root.path().join("member"), "Member".into(), 0, false)
        .await
        .unwrap();
    let group = leader
        .create_group("Free".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    member
        .join_at("Free".into(), loopback(&leader), String::new())
        .await
        .unwrap();
    let item = member.store().text("delayed".into()).await.unwrap();
    let identity = member.read().identity;
    let mut wire = Wire::connect(loopback(&leader), &identity, None)
        .await
        .unwrap();
    member
        .call(
            &mut wire,
            rpc::Request::Publish {
                group,
                item: item.clone(),
                publisher_name: None,
            },
        )
        .await
        .unwrap()
        .expect_ok()
        .unwrap();

    let latest = leader.store().text("newer".into()).await.unwrap();
    leader.publish(group, latest.clone()).await.unwrap();
    member.store().send(&item, &mut wire).await.unwrap();
    assert!(
        matches!(member.reply(&mut wire).await, Err(error) if error.to_string().contains("已有更新的发布"))
    );
    assert_eq!(leader.fetch(group).await.unwrap(), latest);

    let mut wire = Wire::connect(loopback(&leader), &identity, None)
        .await
        .unwrap();
    member
        .call(
            &mut wire,
            rpc::Request::Publish {
                group,
                item: item.clone(),
                publisher_name: None,
            },
        )
        .await
        .unwrap()
        .expect_ok()
        .unwrap();
    leader
        .remove_member(group, identity.device.id.clone())
        .await
        .unwrap();
    member.store().send(&item, &mut wire).await.unwrap();
    assert!(
        matches!(member.reply(&mut wire).await, Err(error) if error.to_string().contains("组员身份已变更"))
    );
    assert_eq!(leader.fetch(group).await.unwrap(), latest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_peer_stays_online_when_the_latest_content_is_unsupported() {
    let root = tempfile::tempdir().unwrap();
    let main = Station::start(&root.path().join("main"), "Main".into(), 0, false)
        .await
        .unwrap();
    let member = Station::start(&root.path().join("member"), "Member".into(), 0, false)
        .await
        .unwrap();
    let group = main
        .create_group("Files".into(), String::new(), GroupMode::MainDevice)
        .await
        .unwrap();
    member
        .join_at("Files".into(), loopback(&main), String::new())
        .await
        .unwrap();
    let item = Item {
        id: Uuid::new_v4(),
        kind: ItemKind::Files,
        created_at: now(),
        preview: String::new(),
        dimensions: None,
        parts: vec![crate::payload::Part {
            name: "large.bin".into(),
            bytes: 128 * 1024 * 1024 + 1,
            folder: false,
        }],
    };
    async fn legacy_call(
        main: &Station,
        member: &Station,
        request: serde_json::Value,
    ) -> rpc::Reply {
        let mut wire = Wire::connect(loopback(main), &member.read().identity, None)
            .await
            .unwrap();
        wire.send(&serde_json::json!({ "port": member.port(), "request": request }))
            .await
            .unwrap();
        wire.receive().await.unwrap()
    }
    let directory = root.path().join("Empty folder");
    std::fs::create_dir(&directory).unwrap();
    let folder = main.store.files(vec![directory]).await.unwrap();
    for item in [item, folder] {
        main.publish(group, item.clone()).await.unwrap();
        let status = legacy_call(
            &main,
            &member,
            serde_json::json!({ "Status": { "group": group, "ticket": null } }),
        )
        .await;
        assert!(matches!(status, rpc::Reply::Status { item: None, .. }));
        let fetch = legacy_call(
            &main,
            &member,
            serde_json::json!({ "Fetch": { "group": group } }),
        )
        .await;
        assert!(matches!(fetch, rpc::Reply::Problem { message } if message.contains("请更新")));
        member.refresh().await;
        assert_eq!(member.snapshot().latest, Some(item));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a local interface with mDNS multicast"]
async fn discovers_open_groups_over_mdns_and_withdraws_them_when_closed() {
    let root = tempfile::tempdir().unwrap();
    let main = Station::start(
        &root.path().join("main-mdns"),
        "发现测试主机".into(),
        0,
        true,
    )
    .await
    .unwrap();
    let observer = Station::start(
        &root.path().join("observer-mdns"),
        "发现测试副机".into(),
        0,
        true,
    )
    .await
    .unwrap();
    let original_name = format!("QA-{}", Uuid::new_v4());
    let id = main
        .create_group(original_name.clone(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    async fn wait_for(observer: &Station, id: Uuid, expected: Option<(&str, &str, bool)>) {
        timeout(Duration::from_secs(12), async {
            loop {
                let snapshot = observer.snapshot();
                let found = snapshot.nearby_groups.iter().find(|group| group.id == id);
                let device_name_matches = found.is_none_or(|group| {
                    observer
                        .local
                        .lock()
                        .unwrap()
                        .discovered
                        .get(&group.device.id)
                        .is_some_and(|device| device.name == group.device.name)
                });
                if found.map(|group| {
                    (
                        group.name.as_str(),
                        group.device.name.as_str(),
                        group.code_required,
                    )
                }) == expected
                    && device_name_matches
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
    }
    wait_for(&observer, id, Some((&original_name, "发现测试主机", false))).await;
    observer.rescan_nearby().await;
    wait_for(&observer, id, Some((&original_name, "发现测试主机", false))).await;
    main.set_device_name(Some("教室主机".into())).unwrap();
    wait_for(&observer, id, Some((&original_name, "教室主机", false))).await;
    main.rename_group(id, "教室剪贴组".into()).await.unwrap();
    wait_for(&observer, id, Some(("教室剪贴组", "教室主机", false))).await;
    main.set_admission(id, true, "备用口令".into())
        .await
        .unwrap();
    wait_for(&observer, id, Some(("教室剪贴组", "教室主机", true))).await;
    main.set_admission(id, false, String::new()).await.unwrap();
    wait_for(&observer, id, None).await;
    main.stop_discovery();
    observer.stop_discovery();
}
