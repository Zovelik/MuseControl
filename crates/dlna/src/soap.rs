//! SOAP calls to UPnP services.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::device::Service;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{action} refused: UPnP error {code} {description}")]
    Fault {
        action: String,
        code: String,
        description: String,
    },
    #[error("{action}: unreadable answer ({status})")]
    Bad { action: String, status: u16 },
}

pub fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("MuseControl/0.1 UPnP/1.1 DLNADOC/1.50")
        .build()
        .expect("HTTP client")
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn envelope(service_type: &str, action: &str, args: &[(&str, &str)]) -> String {
    let mut body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><u:{action} xmlns:u=\"{service_type}\">"
    );
    for (k, v) in args {
        body += &format!("<{k}>{}</{k}>", escape(v));
    }
    body += &format!("</u:{action}></s:Body></s:Envelope>");
    body
}

/// The output arguments of `<{action}Response>`, or the UPnP fault.
pub fn parse_response(
    action: &str,
    status: u16,
    text: &str,
) -> Result<BTreeMap<String, String>, Error> {
    let bad = || Error::Bad {
        action: action.into(),
        status,
    };
    let doc = roxmltree::Document::parse(text).map_err(|_| bad())?;
    let get = |t: &str| {
        doc.descendants()
            .find(|n| n.tag_name().name() == t)
            .and_then(|n| n.text())
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    if !(200..300).contains(&status) || doc.descendants().any(|n| n.tag_name().name() == "Fault") {
        let code = get("errorCode");
        if code.is_empty() {
            return Err(bad());
        }
        return Err(Error::Fault {
            action: action.into(),
            code,
            description: get("errorDescription"),
        });
    }
    let wanted = format!("{action}Response");
    let r = doc
        .descendants()
        .find(|n| n.tag_name().name() == wanted)
        .ok_or_else(bad)?;
    Ok(r.children()
        .filter(|c| c.is_element())
        .map(|c| {
            (
                c.tag_name().name().to_owned(),
                c.text().unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

pub async fn call(
    client: &reqwest::Client,
    service: &Service,
    action: &str,
    args: &[(&str, &str)],
) -> Result<BTreeMap<String, String>, Error> {
    let resp = client
        .post(service.control_url.clone())
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header(
            "SOAPAction",
            format!("\"{}#{action}\"", service.service_type),
        )
        .body(envelope(&service.service_type, action, args))
        .send()
        .await?;
    let status = resp.status().as_u16();
    let text = resp.text().await?;
    parse_response(action, status, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_reads() {
        let e = envelope(
            "urn:schemas-upnp-org:service:AVTransport:1",
            "Seek",
            &[
                ("InstanceID", "0"),
                ("Unit", "REL_TIME"),
                ("Target", "0:01:00"),
            ],
        );
        assert!(e.contains("<u:Seek xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\"><InstanceID>0</InstanceID><Unit>REL_TIME</Unit>"));
        assert!(envelope("t", "A", &[("M", "<a&b>")]).contains("<M>&lt;a&amp;b&gt;</M>"));

        let ok = r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>
<u:GetTransportInfoResponse xmlns:u="urn:schemas-upnp-org:service:AVTransport:1">
<CurrentTransportState>PLAYING</CurrentTransportState><CurrentTransportStatus>OK</CurrentTransportStatus>
</u:GetTransportInfoResponse></s:Body></s:Envelope>"#;
        let out = parse_response("GetTransportInfo", 200, ok).unwrap();
        assert_eq!(out["CurrentTransportState"], "PLAYING");

        let fault = r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><s:Fault>
<faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>
<UPnPError xmlns="urn:schemas-upnp-org:control-1-0"><errorCode>701</errorCode>
<errorDescription>Transition not available</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"#;
        match parse_response("Pause", 500, fault) {
            Err(Error::Fault { code, .. }) => assert_eq!(code, "701"),
            other => panic!("{other:?}"),
        }
        assert!(parse_response("Play", 500, "oops").is_err());
    }
}
