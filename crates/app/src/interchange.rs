//! Handing an edit over to other editors: a CMX 3600 EDL of the main track and the first
//! audio track, and an OpenTimelineIO file of every video and audio track.
use crate::doc::{Clip, Doc, Rate, Span, Ticks, Track, timecode};
use serde_json::{Value, json};
use std::path::Path;

fn frames(t: Ticks, rate: Rate) -> i64 {
    t / rate.frame()
}

/// A CMX 3600 edit decision list: the main track as video events, then the first audio
/// track's clips as audio events, in timecode at the timeline's rate.
pub fn edl(doc: &Doc, title: &str) -> String {
    let rate = doc.rate;
    let drop = rate.den == 1001;
    let mut text = format!("TITLE: {title}\nFCM: {}\n\n", if drop { "DROP FRAME" } else { "NON-DROP FRAME" });
    let mut event = 0;
    let mut add = |kind: &str, span: Span, played: Ticks, name: &str, file: &Path| {
        event += 1;
        text += &format!(
            "{event:03}  AX       {kind:<5} C        {} {} {} {}\n* FROM CLIP NAME: {name}\n* SOURCE FILE: {}\n\n",
            timecode(span.source, rate),
            timecode(span.source + played, rate),
            timecode(span.start, rate),
            timecode(span.end(), rate),
            file.display()
        );
    };
    for clip in &doc.video[0].clips {
        add("V", clip.span(), clip.pace.scale(clip.duration), &clip.name, &clip.path);
    }
    for clip in &doc.audio[0].clips {
        add("A", clip.span(), clip.pace.scale(clip.duration), &clip.name, &clip.path);
    }
    text
}

fn time(t: Ticks, rate: Rate) -> Value {
    json!({ "OTIO_SCHEMA": "RationalTime.1", "rate": rate.fps(), "value": frames(t, rate) })
}

fn range(start: Ticks, len: Ticks, rate: Rate) -> Value {
    json!({ "OTIO_SCHEMA": "TimeRange.1", "start_time": time(start, rate), "duration": time(len, rate) })
}

fn file_url(path: &Path) -> String {
    let forward = path.display().to_string().replace('\\', "/");
    let encoded: String = forward.chars().map(|c| if c == ' ' { "%20".to_owned() } else { c.to_string() }).collect();
    format!("file:///{}", encoded.trim_start_matches('/'))
}

fn otio_track<C: Clip>(track: &Track<C>, name: String, kind: &str, rate: Rate, describe: impl Fn(&C) -> (String, &Path, Ticks)) -> Value {
    let mut children = Vec::new();
    let mut at = 0;
    for clip in &track.clips {
        let span = clip.span();
        if span.start > at {
            children.push(json!({ "OTIO_SCHEMA": "Gap.1", "name": "", "metadata": {}, "effects": [], "markers": [], "enabled": true, "source_range": range(0, span.start - at, rate) }));
        }
        let (label, file, played) = describe(clip);
        children.push(json!({
            "OTIO_SCHEMA": "Clip.2",
            "name": label,
            "metadata": {},
            "effects": [],
            "markers": [],
            "enabled": true,
            "source_range": range(span.source, played, rate),
            "media_references": { "DEFAULT_MEDIA": { "OTIO_SCHEMA": "ExternalReference.1", "name": "", "metadata": {}, "available_range": null, "target_url": file_url(file) } },
            "active_media_reference_key": "DEFAULT_MEDIA",
        }));
        at = span.end();
    }
    json!({ "OTIO_SCHEMA": "Track.1", "name": name, "kind": kind, "metadata": {}, "effects": [], "markers": [], "enabled": true, "source_range": null, "children": children })
}

/// An OpenTimelineIO timeline: every video track from the main one up, then every audio
/// track, gaps where there are no clips, and the markers.
pub fn otio(doc: &Doc, title: &str) -> String {
    let rate = doc.rate;
    let mut tracks: Vec<Value> = doc.video.iter().enumerate().map(|(i, t)| otio_track(t, format!("V{}", i + 1), "Video", rate, |c| (c.name.clone(), c.path.as_path(), c.pace.scale(c.duration)))).collect();
    tracks.extend(doc.audio.iter().enumerate().map(|(i, t)| otio_track(t, format!("A{}", i + 1), "Audio", rate, |c| (c.name.clone(), c.path.as_path(), c.pace.scale(c.duration)))));
    let markers: Vec<Value> = doc
        .markers
        .iter()
        .enumerate()
        .map(|(i, at)| json!({ "OTIO_SCHEMA": "Marker.2", "name": format!("Marker {}", i + 1), "metadata": {}, "color": "WHITE", "comment": "", "marked_range": range(*at, 0, rate) }))
        .collect();
    let timeline = json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": title,
        "metadata": {},
        "global_start_time": null,
        "tracks": { "OTIO_SCHEMA": "Stack.1", "name": "tracks", "metadata": {}, "effects": [], "markers": markers, "enabled": true, "source_range": null, "children": tracks },
    });
    serde_json::to_string_pretty(&timeline).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{AudioClip, Pace, ticks};
    use kaleido_suite_media::mix::Duck;

    fn doc() -> Doc {
        let mut doc = Doc::default();
        doc.audio[0].clips.push(AudioClip {
            id: 9,
            path: "C:\\Music\\Night Drive.mp3".into(),
            stream: 0,
            name: "Night Drive.mp3".into(),
            timeline_start: ticks(2.0),
            source_start: ticks(10.0),
            duration: ticks(3.0),
            max_source_duration: ticks(60.0),
            volume: 1.0,
            muted: false,
            fade_in: 0.0,
            fade_out: 0.0,
            duck: Duck::Off,
            pace: Pace::default(),
        });
        doc.markers.push(ticks(1.0));
        doc
    }

    #[test]
    fn an_edl_lists_each_clip_in_timecode() {
        let text = edl(&doc(), "Trip");
        assert!(text.starts_with("TITLE: Trip\nFCM: NON-DROP FRAME\n"));
        assert!(text.contains("001  AX       A     C        00:00:10:00 00:00:13:00 00:00:02:00 00:00:05:00\n* FROM CLIP NAME: Night Drive.mp3"), "{text}");
    }

    #[test]
    fn an_otio_file_has_gaps_where_tracks_are_empty() {
        let value: Value = serde_json::from_str(&otio(&doc(), "Trip")).unwrap();
        let tracks = value["tracks"]["children"].as_array().unwrap();
        assert_eq!(tracks.iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), ["V1", "A1"]);
        let audio = tracks[1]["children"].as_array().unwrap();
        assert_eq!((audio[0]["OTIO_SCHEMA"].as_str(), audio[0]["source_range"]["duration"]["value"].as_i64()), (Some("Gap.1"), Some(60)));
        assert_eq!(audio[1]["source_range"]["start_time"]["value"], 300);
        assert_eq!(audio[1]["media_references"]["DEFAULT_MEDIA"]["target_url"], "file:///C:/Music/Night%20Drive.mp3");
        assert_eq!(value["tracks"]["markers"][0]["marked_range"]["start_time"]["value"], 30);
    }
}
