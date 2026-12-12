//! UPnP device descriptions.

use anyhow::{Context, Result, anyhow};
use reqwest::Url;

pub const AVTRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub service_type: String,
    pub control_url: Url,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub location: Url,
    pub friendly_name: String,
    pub model_name: String,
    pub services: Vec<Service>,
}

impl Device {
    /// The service whose type starts like `service_type` (any version).
    pub fn service(&self, service_type: &str) -> Option<&Service> {
        let base = service_type
            .rsplit_once(':')
            .map_or(service_type, |(b, _)| b);
        self.services
            .iter()
            .find(|s| s.service_type.starts_with(base))
    }

    pub fn parse(xml: &str, location: Url) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml).context("device description is not XML")?;
        let text = |n: roxmltree::Node, tag: &str| {
            n.descendants()
                .find(|c| c.tag_name().name() == tag)
                .and_then(|c| c.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let root = doc.root_element();
        let base = match text(root, "URLBase") {
            b if b.is_empty() => location.clone(),
            b => Url::parse(&b).unwrap_or(location.clone()),
        };
        let dev = root
            .descendants()
            .find(|n| n.tag_name().name() == "device")
            .ok_or_else(|| anyhow!("no <device> in the description"))?;
        let services = root
            .descendants()
            .filter(|n| n.tag_name().name() == "service")
            .filter_map(|s| {
                Some(Service {
                    service_type: text(s, "serviceType"),
                    control_url: base.join(&text(s, "controlURL")).ok()?,
                })
            })
            .collect();
        Ok(Self {
            location,
            friendly_name: text(dev, "friendlyName"),
            model_name: text(dev, "modelName"),
            services,
        })
    }

    pub async fn fetch(location: &str) -> Result<Self> {
        let url = Url::parse(location)?;
        let xml = crate::soap::http()
            .get(url.clone())
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Self::parse(&xml, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_services() {
        let xml = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><device>
<deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>
<friendlyName>TX-RZ50</friendlyName><modelName>TX-RZ50</modelName>
<serviceList><service>
<serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
<controlURL>/AVTransport/ctrl</controlURL><SCPDURL>/AVTransport/scpd.xml</SCPDURL>
</service></serviceList></device></root>"#;
        let d = Device::parse(
            xml,
            Url::parse("http://192.168.1.20:8888/upnp_descriptor_0").unwrap(),
        )
        .unwrap();
        assert_eq!(d.friendly_name, "TX-RZ50");
        let av = d.service(AVTRANSPORT).unwrap();
        assert_eq!(
            av.control_url.as_str(),
            "http://192.168.1.20:8888/AVTransport/ctrl"
        );
        assert!(
            d.service("urn:schemas-upnp-org:service:AVTransport:2")
                .is_some()
        );
    }
}
