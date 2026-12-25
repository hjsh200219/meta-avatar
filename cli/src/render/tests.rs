use super::*;
use crate::{options::ENGINES, resolve_person};

#[test]
fn registry_and_aliases() {
    let people = json!({"default":{}, "sample":{"aliases":["별칭"]}});
    for (name, key) in [
        (None, "default"),
        (Some("sample"), "sample"),
        (Some("별칭"), "sample"),
    ] {
        assert_eq!(resolve_person(&people, name).unwrap().0, key);
    }
    assert!(resolve_person(&people, Some("미등록")).is_err());
    let data = read_json(&skill_dir().join("people.json")).unwrap();
    assert!(data["default"].is_object());
    for p in data.as_object().unwrap().values() {
        assert!(p["fish_voice"].is_string());
        assert!(p["heygen_avatar"].is_string() || p["fallback_avatar"].is_string());
        assert!(ENGINES.contains(&p["engine"].as_str().unwrap()));
    }
}

#[test]
fn gestures_and_outfits() {
    let data = gestures().unwrap();
    let g = data.as_object().unwrap();
    assert!(g.len() >= 4);
    for v in g.values() {
        assert!(!v["ko"].as_str().unwrap().is_empty());
        let n = v["motion_prompt"].as_str().unwrap().chars().count();
        assert!(n > 0 && n + REST.chars().count() <= 1199);
    }
    let outfits = read_json(&skill_dir().join("outfits.json")).unwrap();
    assert!(outfits["professions"]["general"].is_object());
    for p in outfits["professions"].as_object().unwrap().values() {
        assert!(p["ko"].is_string());
        let opts = p["outfits"].as_object().unwrap();
        assert!(opts.len() >= 2);
        for o in opts.values() {
            let text = o["prompt"].as_str().unwrap();
            assert!(
                o["ko"].is_string()
                    && text.contains("facing the camera")
                    && text.chars().count() <= 1000
            );
        }
    }
}

#[test]
fn cache_is_per_base() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("outfit-looks.json");
    let mut c = read_optional(&file).unwrap();
    assert!(c["A"]["shirt"].is_null());
    c["A"]["shirt"] = json!("look9");
    write_json(&file, &c).unwrap();
    let c = read_optional(&file).unwrap();
    assert_eq!(c["A"]["shirt"], "look9");
    assert!(c["B"]["shirt"].is_null());
}

#[test]
fn scene_boundaries() {
    assert_eq!(
        groups(&[3., 4., 2., 1.3, 3.8, 4., 1.4]),
        vec![vec![0, 1], vec![2, 3, 4], vec![5, 6]]
    );
    assert_eq!(groups(&[13., 2., 2.]), vec![vec![0], vec![1, 2]]);
    assert_eq!(groups(&[4., 3., 1.]), vec![vec![0, 1, 2]]);
    assert!(groups(&[7.; 80]).len() <= 50);
    assert_eq!(
        zoom_ranges(&[6.2, 13.6, 20.4], 27.1),
        vec![(6.2, 13.6), (20.4, 27.1)]
    );
    assert!(zoom_ranges(&[], 10.).is_empty());
    let mut diff = [0.01; 300];
    diff[152] = 0.9;
    diff[100] = 0.95;
    assert_eq!(snap(6., &diff), 6.08);
    diff[149] = 0.9;
    assert_eq!(snap(6., &diff), 5.96);
}
#[test]
fn request_shapes() {
    assert_eq!(rest(&json!({})), Some(REST));
    assert_eq!(rest(&json!({"rest_prompt":false})), None);
    assert_eq!(rest(&json!({"rest_prompt":"x"})), Some("x"));
    let g = json!({"hook":{"motion_prompt":"lean"}});
    let scenes = json!([{"gesture":"hook","look":"L1"},{"gesture":null,"look":"L2"}]);
    let mut spec = Spec {
        engine: "heygen-avatar-6",
        aspect: "9:16",
        title: "t",
        rest: None,
    };
    let assets = vec!["a0".to_owned(), "a1".to_owned()];
    let body = spec.studio(&scenes, &g, &assets);
    assert_eq!(body["type"], "studio");
    assert_eq!(body["scenes"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["scenes"][0]["input"],
        json!({"type":"avatar","avatar_id":"L1","audio_asset_id":"a0","engine":{"type":spec.engine},"motion_prompt":"lean"})
    );
    assert!(body["scenes"][1]["input"].get("motion_prompt").is_none());
    spec.rest = Some("REST");
    let b = spec.studio(&scenes, &g, &assets);
    assert_eq!(b["scenes"][0]["input"]["motion_prompt"], "lean REST");
    assert_eq!(b["scenes"][1]["input"]["motion_prompt"], "REST");
    assert_eq!(spec.single("AV", "as")["motion_prompt"], "REST");
}
