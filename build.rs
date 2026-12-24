//! Windows PE icon generator. The original Vault V comes from web/index.html.
//! No external compiler, SDK discovery, downloads or copyrighted game assets.
//! Resource layout: https://learn.microsoft.com/en-us/windows/win32/menurc/resource-file-formats
//! Standard icon sizes: https://learn.microsoft.com/en-us/windows/win32/menurc/about-icons

use std::{env, fs, path::PathBuf};

const ICON_ID: u16 = 101;
const SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
const V_OUTER: [(f32, f32); 7] = [
    (1., 3.), (8., 3.), (20., 26.), (32., 3.), (39., 3.), (20., 37.), (1., 3.),
];
const V_INNER: [(f32, f32); 7] = [
    (11., 3.), (17., 3.), (20., 9.), (23., 3.), (29., 3.), (20., 20.), (11., 3.),
];

fn word(out: &mut Vec<u8>, value: u16) { out.extend(value.to_le_bytes()); }
fn dword(out: &mut Vec<u8>, value: u32) { out.extend(value.to_le_bytes()); }

fn inside(x: f32, y: f32, polygon: &[(f32, f32)]) -> bool {
    let mut within = false;
    for e in polygon.windows(2) {
        let ((ax, ay), (bx, by)) = (e[0], e[1]);
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            within = !within;
        }
    }
    within
}

// Coordinates normalized to a 40-unit square, including a dark rounded tile
// for contrast on both light and dark Windows taskbars. The glyph is a
// faithful render of the existing two original brand paths, with padding.
fn sample(x: f32, y: f32) -> [u8; 4] {
    let dx = (x - 20.).abs() - 13.;
    let dy = (y - 20.).abs() - 13.;
    let distance = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - 6.;
    if distance > 0. { return [0, 0, 0, 0]; }
    let gx = (x - 20.) / 0.80 + 20.;
    let gy = (y - 20.) / 0.80 + 20.;
    if inside(gx, gy, &V_INNER) { return [122, 206, 199, 255]; }
    if inside(gx, gy, &V_OUTER) { return [255, 177, 144, 255]; }
    if distance > -0.75 { return [102, 72, 94, 255]; }
    // Very subtle violet night gradient, not another brand mark.
    let t = (y / 40.).clamp(0., 1.);
    [(42. - 19. * t).round() as u8, (32. - 10. * t).round() as u8,
      (49. - 19. * t).round() as u8, 255]
}

fn dib(n: u32) -> Vec<u8> {
    let mask_stride = n.div_ceil(32) as usize * 4;
    let mut out = Vec::with_capacity(40 + n as usize * n as usize * 4 + mask_stride * n as usize);
    dword(&mut out, 40);             // BITMAPINFOHEADER
    dword(&mut out, n); dword(&mut out, n * 2); // XOR pixels + AND mask
    word(&mut out, 1); word(&mut out, 32); // planes, bpp
    dword(&mut out, 0);              // BI_RGB
    dword(&mut out, n * n * 4);      // pixel data size
    for _ in 0..4 { dword(&mut out, 0); } // resolution/palette fields
    let mut mask = vec![0u8; mask_stride * n as usize];
    // Bottom-up BGRA with supersampled edges and straight alpha.
    for row in 0..n {
        let y = n - 1 - row;
        for x in 0..n {
            let mut sums = [0u32; 4];
            for dy in 0..4 {
                for dx in 0..4 {
                    let p = sample((x as f32 + (dx as f32 + 0.5) / 4.) * 40. / n as f32,
                                   (y as f32 + (dy as f32 + 0.5) / 4.) * 40. / n as f32);
                    let a = p[3] as u32;
                    for c in 0..3 { sums[c] += p[c] as u32 * a; }
                    sums[3] += a;
                }
            }
            if sums[3] == 0 {
                out.extend([0, 0, 0, 0]);
                mask[row as usize * mask_stride + (x / 8) as usize] |= 0x80 >> (x % 8);
            } else {
                let rgb = |i: usize| ((sums[i] + sums[3] / 2) / sums[3]) as u8;
                out.extend([rgb(2), rgb(1), rgb(0), ((sums[3] + 8) / 16) as u8]);
            }
        }
    }
    out.extend(mask);
    out
}

// RESOURCEHEADER with integer type/name, neutral language, DWORD-aligned data.
// The first record has the required empty Win32 resource marker.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    dword(out, data.len() as u32); dword(out, 32);
    word(out, 0xffff); word(out, kind);
    word(out, 0xffff); word(out, id);
    dword(out, 0); // DataVersion
    word(out, if kind == 0 { 0 } else { 0x30 }); // moveable/pure
    word(out, 0); // neutral LanguageId
    dword(out, 0); dword(out, 0); // Version, Characteristics
    out.extend(data);
    while out.len() % 4 != 0 { out.push(0); }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The distributed application targets Windows MSVC. Other Windows toolchains
    // aren't supported releases; fail explicitly instead of dropping the icon.
    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"));
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let mut group = Vec::new();
    word(&mut group, 0); word(&mut group, 1); word(&mut group, SIZES.len() as u16);
    for (i, n) in SIZES.into_iter().enumerate() {
        let pixels = dib(n);
        let id = (i + 1) as u16;
        resource(&mut res, 3, id, &pixels); // RT_ICON
        group.extend([n as u8, n as u8, 0, 0]); // 0 encodes 256
        word(&mut group, 1); word(&mut group, 32);
        dword(&mut group, pixels.len() as u32); word(&mut group, id);
    }
    resource(&mut res, 14, ICON_ID, &group); // RT_GROUP_ICON
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("vault-icon.res");
    fs::write(&path, res).expect("Write Windows icon resource");
    println!("cargo:rustc-link-arg-bin=vice-city-save-vault={}", path.display());
}
