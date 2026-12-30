use super::*;

/// Diagnostics: write, read back, verify and delete one probe container on
/// `root`. The production path (`Update::submit`, the staged commit,
/// `read`, `delete`) is exercised unchanged; the probe container is gone
/// after the call. The label is the container name, so two runs never share
/// state unless the caller asks them to.
#[cfg(feature = "diagnostics")]
#[must_use]
pub fn write_probe(root: &Path, label: &str) -> String {
    let provider = match Provider::open(root, Some("write-probe")) {
        Ok(provider) => provider,
        Err(hr) => return format!("open failed hr={hr:#x}"),
    };
    let container = provider.container(label);
    let header = b"leila save probe header".to_vec();
    let data: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
    let mut update = Update {
        name: label.to_owned(),
        dir: container.dir.clone(),
        display: Some("Leila write probe".to_owned()),
        changes: Vec::new(),
    };
    // The public update entry points the title calls, not just the submit
    // body: names, data pointers and sizes go through the same parsing.
    let this: This = &OBJECT;
    for (name, blob) in [
        (c"Save Game Header", header.as_slice()),
        (c"Save Game Data", data.as_slice()),
    ] {
        let hr = write_blob(this, &mut update, name.as_ptr(), blob.as_ptr(), blob.len());
        if hr < 0 {
            return format!("write_blob failed hr={hr:#x}");
        }
    }
    let mut block = super::xasync::AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let submitted = submit_async(this, &update, &mut block);
    if submitted < 0 {
        return format!("submit_async failed hr={submitted:#x}");
    }
    super::xasync::XAsyncGetStatus(&mut block, true);
    let submitted = submit_result(this, &mut block);
    if submitted < 0 {
        return format!("submit_result failed hr={submitted:#x}");
    }
    let version = match current_named(&container.dir, label).ok().flatten() {
        Some(version) => version,
        None => return "submit wrote no readable version".to_owned(),
    };
    let blobs = match read(&container, None) {
        Ok(blobs) => blobs,
        Err(hr) => return format!("read failed hr={hr:#x}"),
    };
    let got = |name: &str| blobs.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_slice());
    let matching = got("Save Game Header") == Some(header.as_slice())
        && got("Save Game Data") == Some(data.as_slice());
    let deleted = delete(&provider.root, label) >= 0;
    format!(
        "container={label} version={} blobs={} bytes={} matching={matching} deleted={deleted}",
        version
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        blobs.len(),
        blobs.iter().map(|(_, d)| d.len()).sum::<usize>(),
    )
}
