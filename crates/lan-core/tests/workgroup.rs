use ay_lan_clipboard_core::{GroupMode, ItemKind, Station};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

async fn station(root: &tempfile::TempDir, name: &str) -> Arc<Station> {
    Station::start(&root.path().join(name), name.to_owned(), 0, false)
        .await
        .unwrap()
}

#[test]
fn received_history_survives_restart_and_selected_deletion() {
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let (apk_id, apk_path, text_id) = runtime().block_on(async {
        let sender = station(&root, "Computer").await;
        let receiver = station(&root, "Android").await;
        let group = sender
            .create_group("History".into(), String::new(), GroupMode::MainDevice)
            .await
            .unwrap();
        join(&sender, &receiver, "History", "").await;

        let file = root.path().join("sample.apk");
        fs::write(&file, b"APK test file").unwrap();
        let apk = sender.store().files(vec![file]).await.unwrap();
        sender.publish(group, apk.clone()).await.unwrap();
        assert_eq!(receiver.fetch(group).await.unwrap(), apk);
        let first_receipt = receiver.history().remove(0);
        assert_eq!(first_receipt.publisher, "Computer");
        sender.set_device_name(Some("办公室电脑".into())).unwrap();
        assert_eq!(receiver.fetch(group).await.unwrap(), apk);
        let updated = receiver.history();
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].id, first_receipt.id);
        assert_eq!(updated[0].received_at, first_receipt.received_at);
        assert_eq!(updated[0].publisher, "办公室电脑");
        for item in [
            sender.store().image(vec![13; 80], 20, 20).await.unwrap(),
            sender.store().text("Keep this text".into()).await.unwrap(),
        ] {
            sender.publish(group, item.clone()).await.unwrap();
            assert_eq!(receiver.fetch(group).await.unwrap(), item);
            assert_eq!(receiver.fetch(group).await.unwrap(), item);
        }
        let history = receiver.history();
        assert_eq!(history.len(), 3);
        assert!(history.iter().all(|entry| entry.publisher == "办公室电脑"
            && entry.group_name == "History"
            && entry.received_at > 0));
        assert_eq!(history[1].item.kind, ItemKind::Image);
        let apk = &history[2];
        let path = receiver.store().part_path(&apk.item, 0).unwrap();
        assert_eq!(apk.item.parts[0].name, "sample.apk");
        assert_eq!(apk.item.parts[0].bytes, 13);
        assert_eq!(fs::read(&path).unwrap(), b"APK test file");
        (apk.id, path, history[0].id)
    });
    runtime().block_on(async {
        let receiver = station(&root, "Android").await;
        let history = receiver.history();
        assert_eq!(history.len(), 3);
        assert!(history.iter().all(|entry| entry.publisher == "办公室电脑"));
        let removed = receiver
            .delete_history(vec![apk_id, apk_id, Uuid::new_v4()])
            .await
            .unwrap();
        assert_eq!(removed.removed, 1);
        assert!(!removed.pending_cleanup);
        assert!(!apk_path.exists());
        assert_eq!(
            receiver.history_content(text_id).await.unwrap().kind,
            ItemKind::Text
        );
        assert!(receiver.history_content(apk_id).await.is_err());
    });
    runtime().block_on(async {
        let receiver = station(&root, "Android").await;
        let remaining = receiver.history();
        assert_eq!(remaining.len(), 2);
        let paths: Vec<_> = remaining
            .iter()
            .map(|entry| receiver.store().part_path(&entry.item, 0).unwrap())
            .collect();
        let cleared = receiver.clear_history().await.unwrap();
        assert_eq!(cleared.removed, 2);
        assert_eq!(cleared.retained_copies, 0);
        assert!(!cleared.pending_cleanup);
        assert!(receiver.history().is_empty());
        assert!(paths.iter().all(|path| !path.exists()));
    });
    runtime().block_on(async {
        assert!(station(&root, "Android").await.history().is_empty());
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_the_latest_received_file_clears_its_local_copy() {
    let root = tempfile::tempdir().unwrap();
    let sender = station(&root, "Computer").await;
    let receiver = station(&root, "Android").await;
    let group = sender
        .create_group("File deletion".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    join(&sender, &receiver, "File deletion", "").await;

    let file = root.path().join("latest.apk");
    std::fs::write(&file, b"latest download").unwrap();
    let item = sender.store().files(vec![file]).await.unwrap();
    sender.publish(group, item.clone()).await.unwrap();
    sender.fetch(group).await.unwrap();
    receiver.fetch(group).await.unwrap();
    let download = receiver.store().part_path(&item, 0).unwrap();
    assert!(download.is_file());
    assert_eq!(receiver.local_clipboard(group).await.unwrap(), item);

    let result = receiver
        .delete_history(vec![receiver.history()[0].id])
        .await
        .unwrap();
    assert_eq!(result.removed, 1);
    assert_eq!(result.retained_copies, 0);
    assert!(!result.pending_cleanup);
    assert!(!download.exists());
    assert!(receiver.local_clipboard(group).await.is_err());

    let cleared = sender.clear_history().await.unwrap();
    assert_eq!(cleared.removed, 1);
    assert_eq!(cleared.retained_copies, 1);
    assert!(sender.history().is_empty());
    assert_eq!(receiver.fetch(group).await.unwrap(), item);
    assert_eq!(std::fs::read(download).unwrap(), b"latest download");
}

fn address(station: &Station) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, station.port()))
}

async fn join(leader: &Station, follower: &Station, name: &str, code: &str) -> Uuid {
    follower
        .join_at(name.into(), address(leader), code.into())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enforces_one_handoff_and_keeps_the_last_clipboard() {
    let root = tempfile::tempdir().unwrap();
    let (a, b, c) = tokio::join!(
        station(&root, "A"),
        station(&root, "B"),
        station(&root, "C")
    );
    let group = a
        .create_group("设计组".into(), "同组".into(), GroupMode::MainDevice)
        .await
        .unwrap();
    assert_eq!(join(&a, &b, "设计组", "同组").await, group);
    assert_eq!(join(&a, &c, "设计组", "同组").await, group);
    b.refresh().await;
    let original = a.store().text("共享文本\n第二行".into()).await.unwrap();
    a.publish(group, original.clone()).await.unwrap();

    let (first, second) = tokio::join!(b.request_handoff(group), c.request_handoff(group));
    assert_ne!(first.is_ok(), second.is_ok());
    assert!(a.can_publish(group) && !b.can_publish(group) && !c.can_publish(group));
    a.resolve_handoff(group, a.snapshot().incoming[0].ticket, false)
        .await
        .unwrap();
    let rejected = if first.is_ok() { &b } else { &c };
    rejected.refresh().await;
    assert_eq!(
        rejected
            .snapshot()
            .notice
            .as_ref()
            .map(|notice| notice.message.as_str()),
        Some("当前主设备拒绝了交接请求")
    );

    b.request_handoff(group).await.unwrap();
    let canceled = a.snapshot().incoming[0].ticket;
    b.cancel_handoff(group).await.unwrap();
    assert!(a.snapshot().incoming.is_empty());
    c.request_handoff(group).await.unwrap();
    assert!(a.resolve_handoff(group, canceled, true).await.is_err());
    c.cancel_handoff(group).await.unwrap();
    a.auto_handoff(true).await.unwrap();
    b.request_handoff(group).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !b.can_publish(group) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!a.can_publish(group) && b.can_publish(group) && !c.can_publish(group));
    assert!(a.publish(group, original.clone()).await.is_err());
    assert!(a.snapshot().auto_handoff);
    assert!(!b.snapshot().auto_handoff);
    let policy = b.snapshot().group.unwrap().admission.unwrap();
    assert!(policy.open);
    assert_eq!(policy.code, "同组");
    let received = c.fetch(group).await.unwrap();
    assert_eq!(received, original);
    assert_eq!(
        std::fs::read_to_string(c.store().part_path(&received, 0).unwrap()).unwrap(),
        "共享文本\n第二行"
    );

    // A now has to ask B. A's saved auto-accept preference cannot approve that request.
    a.request_handoff(group).await.unwrap();
    let request = &b.snapshot().incoming[0];
    assert_eq!(request.device_name, "A");
    assert!(b.can_publish(group));
    b.resolve_handoff(group, request.ticket, true)
        .await
        .unwrap();
    assert!(a.can_publish(group) && !b.can_publish(group) && !c.can_publish(group));
    assert_eq!(a.fetch(group).await.unwrap(), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn free_group_members_share_the_latest_and_keep_the_mode_after_admin_handoff() {
    let root = tempfile::tempdir().unwrap();
    let (admin, first, second) = tokio::join!(
        station(&root, "Admin"),
        station(&root, "First"),
        station(&root, "Second")
    );
    let group = admin
        .create_group("Free".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    join(&admin, &first, "Free", "").await;
    join(&admin, &second, "Free", "").await;
    assert!(first.can_publish(group) && second.can_publish(group));
    assert_eq!(first.snapshot().group.unwrap().mode, GroupMode::Free);
    assert!(
        first
            .set_group_mode(group, GroupMode::MainDevice)
            .await
            .is_err()
    );

    first.set_device_name(Some("设计电脑".into())).unwrap();
    first
        .publish(
            group,
            first.store().text("First text".into()).await.unwrap(),
        )
        .await
        .unwrap();
    let original = second.fetch(group).await.unwrap();
    assert_eq!(original.preview, "First text");
    assert_eq!(
        second.snapshot().latest_publisher.as_deref(),
        Some("设计电脑")
    );
    assert_eq!(second.history()[0].publisher, "设计电脑");

    admin
        .set_group_mode(group, GroupMode::MainDevice)
        .await
        .unwrap();
    assert!(
        first
            .publish(
                group,
                first.store().text("Restricted".into()).await.unwrap()
            )
            .await
            .is_err()
    );
    assert_eq!(first.snapshot().group.unwrap().mode, GroupMode::MainDevice);
    assert!(!first.can_publish(group));
    assert_eq!(first.fetch(group).await.unwrap(), original);

    admin.set_group_mode(group, GroupMode::Free).await.unwrap();
    first.check_publish(group).await.unwrap();
    let image_bytes = vec![31; 200_000];
    let image = second
        .store()
        .image(image_bytes.clone(), 400, 500)
        .await
        .unwrap();
    second.set_device_name(Some("测试手机".into())).unwrap();
    second.publish(group, image).await.unwrap();
    let latest = first.fetch(group).await.unwrap();
    assert_eq!(latest.kind, ItemKind::Image);
    assert_eq!(
        std::fs::read(first.store().part_path(&latest, 0).unwrap()).unwrap(),
        image_bytes
    );
    assert_eq!(
        first.snapshot().latest_publisher.as_deref(),
        Some("测试手机")
    );
    assert_eq!(first.history()[0].publisher, "测试手机");

    first.request_handoff(group).await.unwrap();
    admin
        .resolve_handoff(group, admin.snapshot().incoming[0].ticket, true)
        .await
        .unwrap();
    assert_eq!(first.snapshot().group.unwrap().mode, GroupMode::Free);
    assert_eq!(
        first.snapshot().latest_publisher.as_deref(),
        Some("测试手机")
    );
    assert_eq!(admin.fetch(group).await.unwrap(), latest);
    assert_eq!(admin.history()[0].publisher, "测试手机");

    second
        .publish(
            group,
            second.store().text("After handoff".into()).await.unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin.fetch(group).await.unwrap().preview, "After handoff");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn renamed_group_keeps_its_identity_and_name_through_handoff() {
    let root = tempfile::tempdir().unwrap();
    let (admin, member, guest) = tokio::join!(
        station(&root, "Admin"),
        station(&root, "Member"),
        station(&root, "Guest")
    );
    let group = admin
        .create_group("办公室".into(), "口令".into(), GroupMode::Free)
        .await
        .unwrap();
    join(&admin, &member, "办公室", "口令").await;
    let item = admin.store().text("小组共享内容".into()).await.unwrap();
    admin.publish(group, item.clone()).await.unwrap();
    admin
        .create_group("已使用".into(), String::new(), GroupMode::MainDevice)
        .await
        .unwrap();
    assert!(admin.rename_group(group, "已使用".into()).await.is_err());
    assert!(
        member
            .rename_group(group, "普通成员修改".into())
            .await
            .is_err()
    );

    admin
        .rename_group(group, "  会议组  ".into())
        .await
        .unwrap();
    assert_eq!(admin.snapshot().group.unwrap().name, "会议组");
    assert_eq!(member.fetch(group).await.unwrap(), item);
    assert_eq!(member.snapshot().group.unwrap().name, "会议组");
    assert_eq!(join(&admin, &guest, "会议组", "口令").await, group);
    assert_eq!(guest.snapshot().group.unwrap().name, "会议组");
    assert_eq!(join(&admin, &guest, "办公室", "口令").await, group);

    member.request_handoff(group).await.unwrap();
    let request = &admin.snapshot().incoming[0];
    assert_eq!(request.group_name, "会议组");
    admin
        .resolve_handoff(group, request.ticket, true)
        .await
        .unwrap();
    let new_admin_group = member.snapshot().group.unwrap();
    assert_eq!(new_admin_group.id, group);
    assert_eq!(new_admin_group.name, "会议组");
    assert_eq!(new_admin_group.mode, GroupMode::Free);
    assert_eq!(guest.fetch(group).await.unwrap(), item);
    assert_eq!(guest.snapshot().group.unwrap().name, "会议组");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_files_as_a_snapshot_and_transfers_binary_images() {
    let root = tempfile::tempdir().unwrap();
    let (a, b) = tokio::join!(station(&root, "Source"), station(&root, "Destination"));
    let group = a
        .create_group("Files".into(), String::new(), GroupMode::MainDevice)
        .await
        .unwrap();
    join(&a, &b, "Files", "").await;
    let left = root.path().join("left");
    let right = root.path().join("right");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    let first = left.join("财务资料.bin");
    let second = right.join("财务资料.bin");
    let bytes: Vec<_> = (0..180_000).map(|index| (index % 251) as u8).collect();
    std::fs::write(&first, &bytes).unwrap();
    std::fs::write(&second, b"other").unwrap();
    let files = a
        .store()
        .files(vec![first.clone(), second.clone()])
        .await
        .unwrap();
    a.publish(group, files.clone()).await.unwrap();
    std::fs::write(&first, b"source changed").unwrap();
    let fetched = b.fetch(group).await.unwrap();
    assert_eq!(files, fetched);
    assert_eq!(fetched.kind, ItemKind::Files);
    assert_eq!(
        std::fs::read(b.store().part_path(&fetched, 0).unwrap()).unwrap(),
        bytes
    );
    assert_eq!(
        std::fs::read(b.store().part_path(&fetched, 1).unwrap()).unwrap(),
        b"other"
    );
    assert_eq!(
        b.store().part_path(&fetched, 0).unwrap().file_name(),
        first.file_name()
    );
    assert_eq!(
        b.store().part_path(&fetched, 1).unwrap().file_name(),
        second.file_name()
    );

    let picture = a.store().image(vec![8; 240_000], 600, 400).await.unwrap();
    a.publish(group, picture.clone()).await.unwrap();
    let image = b.fetch(group).await.unwrap();
    assert_eq!(image, picture);
    assert_eq!(
        std::fs::read(b.store().part_path(&image, 0).unwrap()).unwrap(),
        vec![8; 240_000]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shares_mixed_paths_and_preserves_nested_and_empty_folders() {
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let (admin, sender, receiver) = tokio::join!(
        station(&root, "Admin"),
        station(&root, "Sender"),
        station(&root, "Receiver")
    );
    let group = admin
        .create_group("Folders".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    join(&admin, &sender, "Folders", "").await;
    join(&admin, &receiver, "Folders", "").await;

    let folder = root.path().join("共享资料");
    let empty = root.path().join("空文件夹");
    let file = root.path().join("说明.txt");
    fs::create_dir_all(folder.join("下一层/空目录")).unwrap();
    fs::create_dir(&empty).unwrap();
    fs::write(folder.join("说明.txt"), b"root").unwrap();
    fs::write(folder.join("下一层/说明.txt"), b"nested").unwrap();
    fs::write(folder.join("下一层/空文件.txt"), b"").unwrap();
    fs::write(&file, b"standalone").unwrap();

    let publication = sender
        .store()
        .files(vec![folder.clone(), empty, file])
        .await
        .unwrap();
    fs::write(folder.join("说明.txt"), b"changed after capture").unwrap();
    sender.publish(group, publication).await.unwrap();

    let fetched = receiver.fetch(group).await.unwrap();
    assert_eq!(fetched.kind, ItemKind::Folders);
    assert_eq!(
        fetched
            .parts
            .iter()
            .map(|part| (part.folder, part.bytes))
            .collect::<Vec<_>>(),
        [(true, 10), (true, 0), (false, 10)]
    );
    assert_eq!(receiver.local_clipboard(group).await.unwrap(), fetched);
    let copy = receiver.store().part_path(&fetched, 0).unwrap();
    assert_eq!(copy.file_name(), folder.file_name());
    assert_eq!(fs::read(copy.join("说明.txt")).unwrap(), b"root");
    assert_eq!(fs::read(copy.join("下一层/说明.txt")).unwrap(), b"nested");
    assert!(fs::read(copy.join("下一层/空文件.txt")).unwrap().is_empty());
    assert!(
        fs::read_dir(copy.join("下一层/空目录"))
            .unwrap()
            .next()
            .is_none()
    );
    let empty = receiver.store().part_path(&fetched, 1).unwrap();
    assert!(fs::read_dir(empty).unwrap().next().is_none());
    let file = receiver.store().part_path(&fetched, 2).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"standalone");

    sender.request_handoff(group).await.unwrap();
    admin
        .resolve_handoff(group, admin.snapshot().incoming[0].ticket, true)
        .await
        .unwrap();
    assert_eq!(receiver.fetch(group).await.unwrap(), fetched);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "writes several 4 GiB snapshots; run in release mode"]
async fn shares_and_hands_off_a_four_gib_file() {
    use std::io::{Read, Seek, SeekFrom, Write};

    let root = tempfile::tempdir().unwrap();
    let (leader, member) = tokio::join!(station(&root, "Source"), station(&root, "Destination"));
    let group = leader
        .create_group("Large files".into(), String::new(), GroupMode::Free)
        .await
        .unwrap();
    join(&leader, &member, "Large files", "").await;

    let limit = 4 * 1024 * 1024 * 1024_u64;
    let source = root.path().join("large.bin");
    let extra = root.path().join("one-byte.bin");
    let marker = b"Share file contents";
    let offsets = [0, limit / 2, limit - marker.len() as u64];
    let mut original = std::fs::File::create(&source).unwrap();
    original.set_len(limit).unwrap();
    for offset in offsets {
        original.seek(SeekFrom::Start(offset)).unwrap();
        original.write_all(marker).unwrap();
    }
    drop(original);
    std::fs::write(&extra, b"x").unwrap();

    let too_large = member
        .store()
        .files(vec![source.clone(), extra])
        .await
        .unwrap_err();
    assert!(too_large.to_string().contains("4 GiB"));
    let file = member.store().files(vec![source]).await.unwrap();
    member.publish(group, file).await.unwrap();
    let received = member.fetch(group).await.unwrap();
    assert_eq!(received, leader.fetch(group).await.unwrap());

    let mut copied = std::fs::File::open(member.store().part_path(&received, 0).unwrap()).unwrap();
    assert_eq!(copied.metadata().unwrap().len(), limit);
    let mut buffer = [0; b"Share file contents".len()];
    for offset in offsets {
        copied.seek(SeekFrom::Start(offset)).unwrap();
        copied.read_exact(&mut buffer).unwrap();
        assert_eq!(buffer, *marker);
    }
    drop(copied);

    member.request_handoff(group).await.unwrap();
    leader
        .resolve_handoff(group, leader.snapshot().incoming[0].ticket, true)
        .await
        .unwrap();
    assert!(member.can_publish(group));
    assert_eq!(member.fetch(group).await.unwrap(), received);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_and_switching_multiple_groups_keeps_content_and_removal_scoped() {
    let root = tempfile::tempdir().unwrap();
    let (a, b, c) = tokio::join!(
        station(&root, "A"),
        station(&root, "B"),
        station(&root, "C")
    );
    let alpha = a
        .create_group("办公室".into(), String::new(), GroupMode::MainDevice)
        .await
        .unwrap();
    let beta = c
        .create_group("会议室".into(), "本周口令".into(), GroupMode::MainDevice)
        .await
        .unwrap();
    join(&a, &b, "办公室", "").await;

    assert!(
        a.join_at("会议室".into(), address(&c), String::new())
            .await
            .is_err()
    );
    assert!(
        a.join_at("会议室".into(), address(&c), "错误口令".into())
            .await
            .is_err()
    );
    assert_eq!(join(&c, &a, "会议室", "本周口令").await, beta);
    assert_eq!(a.active_id(), Some(alpha));
    assert_eq!(a.snapshot().groups.len(), 2);

    c.set_admission(beta, false, "本周口令".into())
        .await
        .unwrap();
    assert!(
        b.join_at("会议室".into(), address(&c), "本周口令".into())
            .await
            .is_err()
    );
    c.set_admission(beta, true, "本周口令".into())
        .await
        .unwrap();
    join(&c, &b, "会议室", "本周口令").await;
    assert_eq!(b.active_id(), Some(alpha));

    let left = a.store().text("办公室专用".into()).await.unwrap();
    let right = c.store().text("会议室专用".into()).await.unwrap();
    a.publish(alpha, left.clone()).await.unwrap();
    c.publish(beta, right.clone()).await.unwrap();
    assert!(a.fetch(beta).await.is_err());
    a.select_group(beta).unwrap();
    assert_eq!(a.fetch(beta).await.unwrap(), right);
    assert!(a.publish(alpha, left.clone()).await.is_err());
    assert_eq!(b.fetch(alpha).await.unwrap(), left);

    let device = b.snapshot().device.id;
    a.remove_member(alpha, device.clone()).await.unwrap();
    b.refresh().await;
    assert_eq!(b.active_id(), None);
    assert_eq!(b.snapshot().groups.len(), 1);
    let removal = b.snapshot().notice.unwrap();
    assert_eq!(removal.message, "本机已被移出「办公室」");
    b.dismiss_notice(Uuid::new_v4());
    assert_eq!(b.snapshot().notice.unwrap().id, removal.id);
    b.dismiss_notice(removal.id);
    b.refresh().await;
    assert!(b.snapshot().notice.is_none());
    assert!(
        b.join_at("办公室".into(), address(&a), String::new())
            .await
            .is_err()
    );
    a.allow_rejoin(alpha, device.clone()).await.unwrap();
    join(&a, &b, "办公室", "").await;
    assert_eq!(b.active_id(), Some(alpha));
    b.select_group(beta).unwrap();
    b.leave_group(beta).await.unwrap();
    assert_eq!(b.active_id(), None);
    b.refresh().await;
    assert_eq!(b.snapshot().groups.len(), 1);
    assert!(
        !c.snapshot()
            .group
            .unwrap()
            .devices
            .iter()
            .any(|member| member.id == device)
    );
    assert!(c.leave_group(beta).await.is_err());
}
