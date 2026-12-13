//! DIDL-Lite: how a track is described to the renderer.

use crate::soap::escape;

/// What the renderer shows about a track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMeta {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub duration_s: Option<f64>,
    /// Address of the track on our HTTP server.
    pub url: String,
    pub mime: String,
    pub size: Option<u64>,
    pub cover_url: Option<String>,
    /// An endless stream (no seeking, no length).
    pub live: bool,
}

/// `H:MM:SS.000`, the form of a DIDL `duration` attribute.
fn didl_duration(secs: f64) -> String {
    let ms = (secs.max(0.0) * 1000.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// DLNA profile name, when the format has one the receiver lists.
fn profile(mime: &str) -> &'static str {
    match mime {
        "audio/mpeg" => "DLNA.ORG_PN=MP3;",
        _ => "",
    }
}

/// The `contentFeatures.dlna.org` / protocolInfo fourth field: byte seeking, streaming.
pub fn features(mime: &str) -> String {
    format!(
        "{}DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000",
        profile(mime)
    )
}

pub fn didl(t: &TrackMeta) -> String {
    let mut item = format!("<dc:title>{}</dc:title>", escape(&t.title));
    if let Some(a) = &t.artist {
        item += &format!(
            "<dc:creator>{0}</dc:creator><upnp:artist>{0}</upnp:artist>",
            escape(a)
        );
    }
    if let Some(a) = &t.album {
        item += &format!("<upnp:album>{}</upnp:album>", escape(a));
    }
    if let Some(n) = t.track_number {
        item += &format!("<upnp:originalTrackNumber>{n}</upnp:originalTrackNumber>");
    }
    if let Some(c) = &t.cover_url {
        item += &format!("<upnp:albumArtURI>{}</upnp:albumArtURI>", escape(c));
    }
    item += if t.live {
        "<upnp:class>object.item.audioItem.audioBroadcast</upnp:class>"
    } else {
        "<upnp:class>object.item.audioItem.musicTrack</upnp:class>"
    };
    let fourth = if t.live {
        crate::live::LIVE_FEATURES.to_owned()
    } else {
        features(&t.mime)
    };
    let mut res = format!(
        "<res protocolInfo=\"http-get:*:{}:{fourth}\"",
        escape(&t.mime),
    );
    if let Some(d) = t.duration_s {
        res += &format!(" duration=\"{}\"", didl_duration(d));
    }
    if let Some(s) = t.size {
        res += &format!(" size=\"{s}\"");
    }
    res += &format!(">{}</res>", escape(&t.url));
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
<item id=\"1\" parentID=\"0\" restricted=\"1\">{item}{res}</item></DIDL-Lite>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_a_track() {
        let t = TrackMeta {
            title: "Song & Dance".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            track_number: Some(3),
            duration_s: Some(205.5),
            url: "http://192.168.1.10:5000/t/7.mp3".into(),
            mime: "audio/mpeg".into(),
            size: Some(1234),
            cover_url: Some("http://192.168.1.10:5000/c/2.jpg".into()),
            live: false,
        };
        let d = didl(&t);
        assert!(d.contains("<dc:title>Song &amp; Dance</dc:title>"));
        assert!(d.contains("<upnp:artist>Artist</upnp:artist>"));
        assert!(
            d.contains("<upnp:albumArtURI>http://192.168.1.10:5000/c/2.jpg</upnp:albumArtURI>")
        );
        assert!(d.contains("protocolInfo=\"http-get:*:audio/mpeg:DLNA.ORG_PN=MP3;DLNA.ORG_OP=01"));
        assert!(d.contains(
            "duration=\"0:03:25.500\" size=\"1234\">http://192.168.1.10:5000/t/7.mp3</res>"
        ));
        // Valid XML once escaped into a SOAP argument and back.
        roxmltree::Document::parse(&d).unwrap();
    }
}
