//! A gallery transfer borrows the connected port on its owning thread
//! and streams 1024-byte X5 `GALLERY_DATA` packets with 4KB ACK windows.
use super::SerialPort;
use crate::{
    application::ControlCmd,
    windows_process::{confirm, sha256_bytes_hex},
};
use monolith_core::wire;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

const CHUNK_BYTES: usize = wire::GALLERY_CHUNK_BYTES;
pub type ProgressFn = Box<dyn FnMut(u8, u8) + Send>;

pub enum Payload {
    Static { bytes: Vec<u8>, slot: Option<u8> },
    Clip(Vec<u8>, u16, u16),
    Delete { slot: u8, port: std::sync::Arc<str> },
    Clear(std::sync::Arc<str>),
}
#[derive(Clone, Copy, PartialEq)]
struct Inventory {
    mask: u16,
    clip: bool,
}

pub struct Request {
    connection: u64,
    operation: Operation,
    reply: mpsc::Sender<Result<Response, String>>,
}
enum Operation {
    List,
    Submit(Inventory, Payload, String, Option<ProgressFn>),
}
enum Response {
    List(Inventory),
    Done(String),
}

fn is_gallery_event(ev: &wire::Event) -> bool {
    matches!(
        ev,
        wire::Event::GalList { .. }
            | wire::Event::GalCleared
            | wire::Event::GalDeleted
            | wire::Event::GalErr(_)
            | wire::Event::GalReady { .. }
            | wire::Event::GalAck { .. }
            | wire::Event::GalOk { .. }
    )
}

pub(super) fn manifest(sp: &SerialPort) -> Result<(u16, bool), String> {
    inventory(sp).map(|x| (x.mask, x.clip))
}

fn inventory(sp: &SerialPort) -> Result<Inventory, String> {
    sp.send_command(&wire::Command::GalList)?;
    match sp.wait_for_event(is_gallery_event, "GAL_LIST", Duration::from_secs(3))? {
        wire::Event::GalList { mask, clip } => Ok(Inventory { mask, clip }),
        wire::Event::GalErr(reason) => Err(format!("设备拒绝清单查询: {reason}")),
        _ => Err("设备未报告画廊清单".into()),
    }
}

// Runs on the existing Studio conversion worker. Dialogs and hashing never
// occupy the link thread. Recheck the manifest before a destructive change.
pub fn submit(
    tx: &mpsc::Sender<ControlCmd>,
    connection: u64,
    payload: Payload,
) -> Result<String, String> {
    submit_with_confirmation(tx, connection, payload, None, confirm)
}

pub fn submit_with_progress(
    tx: &mpsc::Sender<ControlCmd>,
    connection: u64,
    payload: Payload,
    progress: ProgressFn,
) -> Result<String, String> {
    submit_with_confirmation(tx, connection, payload, Some(progress), confirm)
}

fn pick_poster_slot(mask: u16, target: Option<u8>) -> Result<u8, String> {
    match target {
        Some(slot) if slot < 10 => Ok(slot),
        Some(_) => Err("无效的海报槽位".into()),
        None => Ok((0..10).find(|i| mask & (1 << i) == 0).unwrap_or(0)),
    }
}

fn submit_with_confirmation(
    tx: &mpsc::Sender<ControlCmd>,
    connection: u64,
    payload: Payload,
    progress: Option<ProgressFn>,
    confirm: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let request = |operation| {
        let (reply, rx) = mpsc::channel();
        tx.send(ControlCmd::Gallery(Request {
            connection,
            operation,
            reply,
        }))
        .map_err(|_| "Agent 已退出")?;
        rx.recv().map_err(|_| "设备断开或正在维护")?
    };
    let Response::List(before) = request(Operation::List)? else {
        return Err("无效清单".into());
    };
    let sha = match &payload {
        Payload::Static { bytes, slot } => {
            if !(128..=600 * 1024).contains(&bytes.len()) {
                return Err("无效的海报体积".into());
            }
            let chosen = pick_poster_slot(before.mask, *slot)?;
            if before.mask & (1 << chosen) != 0 {
                let prompt = if slot.is_some() {
                    format!("槽位 #{:02} 已有海报，确认覆盖该槽位？", chosen + 1)
                } else {
                    "画廊已满，确认覆盖第 1 张海报？".to_string()
                };
                if !confirm(&prompt) {
                    return Err("已取消覆盖".into());
                }
            }
            sha256_bytes_hex(bytes)
        }
        Payload::Clip(bytes, _, _) => {
            if !(128..=crate::gallery_upload::MAX_CLIP_BYTES).contains(&bytes.len()) {
                return Err("无效的动态海报体积".into());
            }
            if before.clip && !confirm("确认替换现有动态壁纸？") {
                return Err("已取消覆盖".into());
            }
            sha256_bytes_hex(bytes)
        }
        Payload::Delete { slot, port } => {
            if *slot == wire::GALLERY_CLIP_SLOT as u8 {
                if !before.clip {
                    return Err("当前没有已载入的动态壁纸".into());
                }
                if !confirm(&format!("确认永久删除副屏 {port} 上的 LIVE 动态壁纸？"))
                {
                    return Ok("已取消删除".into());
                }
            } else if *slot < 10 {
                if before.mask & (1 << *slot) == 0 {
                    return Err(format!("槽位 #{:02} 当前为空", slot + 1));
                }
                if !confirm(&format!(
                    "确认永久删除副屏 {port} 槽位 #{:02} 的海报？",
                    slot + 1
                )) {
                    return Ok("已取消删除".into());
                }
            } else {
                return Err("无效的画廊槽位".into());
            }
            String::new()
        }
        Payload::Clear(port) => {
            let live = if before.clip { "和动态壁纸" } else { "" };
            if !confirm(&format!(
                "确认永久删除副屏 {port} 上的全部 {} 张海报{live}？",
                before.mask.count_ones()
            )) {
                return Ok("已取消清空".into());
            }
            String::new()
        }
    };
    match request(Operation::Submit(before, payload, sha, progress))? {
        Response::Done(msg) => Ok(msg),
        _ => Err("设备未确认写入".into()),
    }
}

impl Request {
    pub(super) fn reject(self) {
        let _ = self.reply.send(Err("副屏已断开或正在执行其他操作".into()));
    }

    pub(super) fn execute(
        self,
        sp: &SerialPort,
        connection: u64,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        if self.connection != connection {
            self.reject();
            return Ok(());
        }
        let mut raw = false;
        let answer = (|| {
            let current = inventory(sp)?;
            let Operation::Submit(before, payload, sha, progress) = self.operation else {
                return Ok(Response::List(current));
            };
            if current != before {
                return Err("画廊内容已变化，请重新操作".to_string());
            }
            if stop.load(Ordering::Acquire) {
                return Err("已退出".into());
            }
            let (bytes, slot, cmd, msg) = match payload {
                Payload::Delete { slot, .. } => {
                    let is_clip = slot == wire::GALLERY_CLIP_SLOT as u8;
                    let cmd = if is_clip {
                        wire::Command::ClipDel
                    } else {
                        wire::Command::GalDel(slot)
                    };
                    sp.send_command(&cmd)?;
                    return match sp.wait_for_event(
                        is_gallery_event,
                        "GAL_DELETED",
                        Duration::from_secs(5),
                    )? {
                        wire::Event::GalDeleted => Ok(Response::Done(if is_clip {
                            "已删除 LIVE 动态壁纸".into()
                        } else {
                            format!("已删除槽位 #{:02} 的海报", slot + 1)
                        })),
                        wire::Event::GalErr(reason) => Err(format!("$GAL_ERR,{reason}")),
                        other => Err(format!("删除失败: {other:?}")),
                    };
                }
                Payload::Clear(_) => {
                    sp.send_command(&wire::Command::GalClear)?;
                    return match sp.wait_for_event(
                        is_gallery_event,
                        "GAL_CLEARED",
                        Duration::from_secs(8),
                    )? {
                        wire::Event::GalCleared => Ok(Response::Done("已清空副屏画廊".into())),
                        wire::Event::GalErr(reason) => Err(format!("$GAL_ERR,{reason}")),
                        other => Err(format!("清空失败: {other:?}")),
                    };
                }
                Payload::Static { bytes, slot } => {
                    let slot = pick_poster_slot(current.mask, slot)?;
                    let cmd = wire::Command::GalPut {
                        slot,
                        total_size: bytes.len() as u32,
                        sha256_hex: sha,
                    };
                    (bytes, slot, cmd, format!("海报已写入槽位 #{:02}", slot + 1))
                }
                Payload::Clip(bytes, frames, fps) => {
                    let cmd = wire::Command::ClipPut {
                        total_size: bytes.len() as u32,
                        sha256_hex: sha,
                    };
                    (
                        bytes,
                        wire::GALLERY_CLIP_SLOT as u8,
                        cmd,
                        format!("动态壁纸已写入 ({frames} 帧 @ {fps}fps)"),
                    )
                }
            };
            raw = true;
            stream_gallery_payload_via_usb(sp, slot, &cmd, &bytes, msg, stop, progress)
                .map(Response::Done)
        })();
        let reset = raw && answer.is_err();
        let _ = self.reply.send(answer);
        if reset {
            Err("画廊传输中断".into())
        } else {
            Ok(())
        }
    }
}

fn check_ack(ev: &wire::Event, end: usize) -> Result<(), String> {
    match ev {
        wire::Event::GalAck { offset } if *offset as usize == end => Ok(()),
        other => Err(format!("上传偏移应为 {end}，收到 {other:?}")),
    }
}

fn stream_gallery_payload_via_usb(
    sp: &SerialPort,
    slot: u8,
    begin_cmd: &wire::Command,
    payload: &[u8],
    ok_msg: String,
    stop: &AtomicBool,
    mut progress: Option<ProgressFn>,
) -> Result<String, String> {
    sp.send_command(begin_cmd)?;
    match sp.wait_for_event(is_gallery_event, "GAL_READY", Duration::from_secs(5))? {
        wire::Event::GalReady {
            chunk_size,
            slot: got_slot,
        } if chunk_size as usize == CHUNK_BYTES && got_slot == slot => {}
        other => return Err(format!("副屏拒绝上传或槽位不符 {other:?}")),
    }
    if let Some(cb) = progress.as_mut() {
        cb(slot, 0);
    }
    let mut sent = 0;
    let total = payload.len().max(1);
    for chunk in payload.chunks(CHUNK_BYTES) {
        if stop.load(Ordering::Acquire) {
            return Err("上传已中止".into());
        }
        for (i, part) in chunk.chunks(1024).enumerate() {
            sp.write_raw(&wire::packet(
                wire::GALLERY_DATA,
                (sent + i * 1024) as u32,
                part,
            ))?;
        }
        sent += chunk.len();
        let ack = sp.wait_for_event(is_gallery_event, "GAL_ACK", Duration::from_secs(6))?;
        check_ack(&ack, sent)?;
        if let Some(cb) = progress.as_mut() {
            cb(slot, ((sent * 100) / total).min(100) as u8);
        }
    }
    match sp.wait_for_event(is_gallery_event, "GAL_OK", Duration::from_secs(8))? {
        wire::Event::GalOk { slot: got_slot, .. } if got_slot == slot => Ok(ok_msg),
        other => Err(format!("副屏未确认写入目标槽位 {other:?}")),
    }
}

#[test]
fn clear_keeps_the_device_and_manifest_from_before_confirmation() {
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        submit_with_confirmation(&tx, 7, Payload::Clear("COM4".into()), None, |message| {
            assert!(message.contains("COM4") && message.contains("2 张"));
            true
        })
    });
    let ControlCmd::Gallery(list) = rx.recv().unwrap() else {
        panic!()
    };
    assert_eq!(list.connection, 7);
    assert!(matches!(list.operation, Operation::List));
    let before = Inventory {
        mask: 5,
        clip: true,
    };
    assert!(list.reply.send(Ok(Response::List(before))).is_ok());
    let ControlCmd::Gallery(clear) = rx.recv().unwrap() else {
        panic!()
    };
    assert_eq!(clear.connection, 7);
    assert!(
        matches!(&clear.operation, Operation::Submit(snapshot, Payload::Clear(_), _, _) if *snapshot == before)
    );
    clear.reject();
    assert!(worker.join().unwrap().is_err());
}

#[test]
fn targeted_slot_overwrite_and_single_slot_delete_validate_manifest() {
    let before = Inventory {
        mask: 0b00_0001_0001, // slots #01 and #05 occupied
        clip: false,
    };

    // 1. Uploading to empty slot #03 requires NO confirmation
    {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            submit_with_confirmation(
                &tx,
                9,
                Payload::Static {
                    bytes: vec![0xFF; 256],
                    slot: Some(2),
                },
                None,
                |_| panic!("empty slot should not ask for overwrite confirmation"),
            )
        });
        let ControlCmd::Gallery(list) = rx.recv().unwrap() else {
            panic!()
        };
        list.reply.send(Ok(Response::List(before))).unwrap();
        let ControlCmd::Gallery(sub) = rx.recv().unwrap() else {
            panic!()
        };
        assert!(matches!(
            sub.operation,
            Operation::Submit(_, Payload::Static { slot: Some(2), .. }, _, _)
        ));
        sub.reply
            .send(Ok(Response::Done("海报已写入槽位 #03".into())))
            .unwrap();
        assert_eq!(worker.join().unwrap().unwrap(), "海报已写入槽位 #03");
    }

    // 2. Uploading to occupied slot #05 asks for confirmation referencing #05
    {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            submit_with_confirmation(
                &tx,
                9,
                Payload::Static {
                    bytes: vec![0xAA; 256],
                    slot: Some(4),
                },
                None,
                |msg| {
                    assert!(msg.contains("#05"));
                    false
                },
            )
        });
        let ControlCmd::Gallery(list) = rx.recv().unwrap() else {
            panic!()
        };
        list.reply.send(Ok(Response::List(before))).unwrap();
        assert!(worker.join().unwrap().is_err());
    }

    // 3. Deleting empty LIVE slot fails immediately without submitting a command
    {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            submit_with_confirmation(
                &tx,
                9,
                Payload::Delete {
                    slot: wire::GALLERY_CLIP_SLOT as u8,
                    port: "COM4".into(),
                },
                None,
                |_| panic!("empty clip should not prompt"),
            )
        });
        let ControlCmd::Gallery(list) = rx.recv().unwrap() else {
            panic!()
        };
        list.reply.send(Ok(Response::List(before))).unwrap();
        assert!(worker.join().unwrap().is_err());
    }
}

#[test]
fn ack_requires_exact_offset() {
    assert!(check_ack(&wire::Event::GalAck { offset: 4096 }, 4096).is_ok());
    for bad in [
        wire::Event::GalAck { offset: 4096 },
        wire::Event::GalOk { slot: 1, count: 2 },
        wire::Event::GalErr("WRITE_FAIL".into()),
    ] {
        assert!(check_ack(&bad, 8192).is_err());
    }
}
