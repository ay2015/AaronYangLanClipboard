use crate::group::{Identity, NOISE, encode_key};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use snow::{HandshakeState, TransportState};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

pub(crate) const CHUNK: usize = 60 * 1024;
const MAX_PACKET: usize = CHUNK + 16;
pub(crate) const CONTROL_LIMIT: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) struct Wire {
    stream: TcpStream,
    transport: TransportState,
    pub peer: String,
    packet: Vec<u8>,
}

impl Wire {
    pub async fn connect(
        address: SocketAddr,
        identity: &Identity,
        peer: Option<&str>,
    ) -> Result<Self> {
        let stream = timeout(Duration::from_millis(850), TcpStream::connect(address)).await??;
        let wire = timeout(TIMEOUT, Self::handshake(stream, identity, true)).await??;
        ensure!(
            peer.is_none_or(|id| wire.peer == id),
            "对方的设备身份与配对记录不符"
        );
        Ok(wire)
    }

    pub async fn accept(stream: TcpStream, identity: &Identity) -> Result<Self> {
        timeout(TIMEOUT, Self::handshake(stream, identity, false)).await?
    }

    async fn handshake(mut stream: TcpStream, identity: &Identity, initiate: bool) -> Result<Self> {
        stream.set_nodelay(true)?;
        let builder = snow::Builder::new(NOISE.parse()?)
            .prologue(b"ay-clipboard/transport/v1")?
            .local_private_key(&identity.noise_secret)?;
        let mut handshake = if initiate {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        if !initiate {
            Self::read_handshake(&mut stream, &mut handshake).await?;
        }
        Self::write_handshake(&mut stream, &mut handshake).await?;
        Self::read_handshake(&mut stream, &mut handshake).await?;
        if initiate {
            Self::write_handshake(&mut stream, &mut handshake).await?;
        }
        let peer = encode_key(
            handshake
                .get_remote_static()
                .context("无法确认对方设备身份")?,
        );
        Ok(Self {
            stream,
            transport: handshake.into_transport_mode()?,
            peer,
            packet: vec![0; MAX_PACKET],
        })
    }

    async fn write_handshake(stream: &mut TcpStream, noise: &mut HandshakeState) -> Result<()> {
        let mut output = [0; 256];
        let len = noise.write_message(&[], &mut output)?;
        stream.write_u16(len as u16).await?;
        stream.write_all(&output[..len]).await?;
        Ok(())
    }

    async fn read_handshake(stream: &mut TcpStream, noise: &mut HandshakeState) -> Result<()> {
        let len = stream.read_u16().await? as usize;
        ensure!((1..=256).contains(&len), "无效的设备握手");
        let mut packet = [0; 256];
        let mut payload = [0; 256];
        stream.read_exact(&mut packet[..len]).await?;
        ensure!(
            noise.read_message(&packet[..len], &mut payload)? == 0,
            "无效的设备握手内容"
        );
        Ok(())
    }

    pub async fn write_packet(&mut self, data: &[u8]) -> Result<()> {
        ensure!((1..=CHUNK).contains(&data.len()), "传输分片大小无效");
        let len = self.transport.write_message(data, &mut self.packet)?;
        timeout(TIMEOUT, async {
            self.stream.write_u16(len as u16).await?;
            self.stream.write_all(&self.packet[..len]).await
        })
        .await
        .context("设备间发送数据超时")??;
        Ok(())
    }

    pub async fn read_packet(&mut self, output: &mut [u8]) -> Result<usize> {
        let len = timeout(TIMEOUT, self.stream.read_u16())
            .await
            .context("等待对方发送数据超时")?? as usize;
        ensure!(
            (17..=MAX_PACKET).contains(&len) && len - 16 <= output.len(),
            "传输分片大小无效"
        );
        timeout(TIMEOUT, self.stream.read_exact(&mut self.packet[..len]))
            .await
            .context("设备间接收数据超时")??;
        Ok(self.transport.read_message(&self.packet[..len], output)?)
    }

    pub async fn send(&mut self, message: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(message)?;
        ensure!(bytes.len() <= CONTROL_LIMIT, "工作组消息太大");
        self.write_packet(&(bytes.len() as u32).to_be_bytes())
            .await?;
        for part in bytes.chunks(CHUNK) {
            self.write_packet(part).await?;
        }
        Ok(())
    }

    pub async fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut count = [0; 4];
        ensure!(self.read_packet(&mut count).await? == 4, "消息长度无效");
        let size = u32::from_be_bytes(count) as usize;
        ensure!((1..=CONTROL_LIMIT).contains(&size), "工作组消息太大");
        let mut bytes = vec![0; size];
        let mut offset = 0;
        while offset < size {
            offset += self.read_packet(&mut bytes[offset..]).await?;
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}
