//! AVTransport control of one renderer.

use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::device::{AVTRANSPORT, Device, Service};
use crate::didl::{TrackMeta, didl};
use crate::soap::{self, Error};
use crate::{format_time, local_ip_towards, parse_time, ssdp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    Stopped,
    Playing,
    Paused,
    Transitioning,
    NoMedia,
    Other,
}

impl TransportState {
    pub fn parse(s: &str) -> Self {
        match s {
            "STOPPED" => Self::Stopped,
            "PLAYING" => Self::Playing,
            "PAUSED_PLAYBACK" => Self::Paused,
            "TRANSITIONING" => Self::Transitioning,
            "NO_MEDIA_PRESENT" => Self::NoMedia,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PositionInfo {
    pub track_uri: String,
    pub position_s: Option<f64>,
    pub duration_s: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Renderer {
    pub device: Device,
    av: Service,
    client: reqwest::Client,
}

impl Renderer {
    pub fn new(device: Device) -> Result<Self> {
        let av = device
            .service(AVTRANSPORT)
            .context("the renderer has no AVTransport service")?
            .clone();
        Ok(Self {
            device,
            av,
            client: soap::http(),
        })
    }

    pub async fn open(location: &str) -> Result<Self> {
        Self::new(Device::fetch(location).await?)
    }

    /// Finds the renderer at `host` (searching from the address on its network).
    pub async fn find(host: IpAddr, wait: Duration) -> Result<Self> {
        let local = local_ip_towards(host).ok();
        let replies = ssdp::search(local, Some(host), ssdp::MEDIA_RENDERER, wait).await?;
        for r in replies.iter().filter(|r| r.from == host) {
            if let Ok(d) = Self::open(&r.location).await {
                return Ok(d);
            }
        }
        bail!("no DLNA renderer answered at {host}")
    }

    pub fn location(&self) -> &str {
        self.device.location.as_str()
    }

    async fn call(
        &self,
        action: &str,
        args: &[(&str, &str)],
    ) -> Result<std::collections::BTreeMap<String, String>, Error> {
        let mut all = vec![("InstanceID", "0")];
        all.extend_from_slice(args);
        soap::call(&self.client, &self.av, action, &all).await
    }

    /// Sets the track; some renderers refuse metadata, then it is sent without.
    pub async fn set_track(&self, t: &TrackMeta) -> Result<(), Error> {
        let meta = didl(t);
        match self
            .call(
                "SetAVTransportURI",
                &[("CurrentURI", &t.url), ("CurrentURIMetaData", &meta)],
            )
            .await
        {
            Err(Error::Fault { .. }) => self
                .call(
                    "SetAVTransportURI",
                    &[("CurrentURI", &t.url), ("CurrentURIMetaData", "")],
                )
                .await
                .map(drop),
            r => r.map(drop),
        }
    }

    /// The track that follows without a gap; `None` clears it.
    pub async fn set_next(&self, t: Option<&TrackMeta>) -> Result<(), Error> {
        let (url, meta) = t.map_or((String::new(), String::new()), |t| (t.url.clone(), didl(t)));
        self.call(
            "SetNextAVTransportURI",
            &[("NextURI", &url), ("NextURIMetaData", &meta)],
        )
        .await
        .map(drop)
    }

    pub async fn play(&self) -> Result<(), Error> {
        self.call("Play", &[("Speed", "1")]).await.map(drop)
    }

    pub async fn pause(&self) -> Result<(), Error> {
        self.call("Pause", &[]).await.map(drop)
    }

    pub async fn stop(&self) -> Result<(), Error> {
        self.call("Stop", &[]).await.map(drop)
    }

    pub async fn seek(&self, secs: f64) -> Result<(), Error> {
        let target = format_time(secs);
        self.call("Seek", &[("Unit", "REL_TIME"), ("Target", &target)])
            .await
            .map(drop)
    }

    pub async fn transport_state(&self) -> Result<TransportState, Error> {
        let out = self.call("GetTransportInfo", &[]).await?;
        Ok(TransportState::parse(
            out.get("CurrentTransportState").map_or("", |s| s.as_str()),
        ))
    }

    pub async fn position(&self) -> Result<PositionInfo, Error> {
        let out = self.call("GetPositionInfo", &[]).await?;
        let get = |k: &str| out.get(k).cloned().unwrap_or_default();
        Ok(PositionInfo {
            track_uri: get("TrackURI"),
            position_s: parse_time(&get("RelTime")),
            duration_s: parse_time(&get("TrackDuration")).filter(|d| *d > 0.0),
        })
    }
}
