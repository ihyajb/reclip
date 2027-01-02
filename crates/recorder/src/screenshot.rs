//! Writes one picture of the game as a PNG, away from the capture threads.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Local};
use reclip_video::Image;

use crate::mux;

/// Never replaces another file. Two in one second get a number.
pub fn save(image: &Image, folder: &Path, game: &str, when: DateTime<Local>) -> Result<PathBuf> {
    fs::create_dir_all(folder).with_context(|| format!("Cannot open {}", folder.display()))?;
    let mut file = tempfile::Builder::new()
        .prefix(".reclip-")
        .suffix(".png.part")
        .tempfile_in(folder)
        .with_context(|| format!("Cannot write to {}", folder.display()))?;
    write(image, io::BufWriter::new(&mut file))?;
    file.as_file()
        .sync_all()
        .context("Could not flush the picture to disk")?;
    let base = mux::clip_name(game, when);
    for index in 0..1000 {
        let path = folder.join(mux::numbered(&base, index, "png"));
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => file = e.file,
            Err(e) => return Err(e.error).context("Cannot name the screenshot"),
        }
    }
    anyhow::bail!("Too many screenshots have this name")
}

fn write(image: &Image, output: impl io::Write) -> Result<()> {
    let (width, height) = (image.width as usize, image.height as usize);
    ensure!(
        width > 0 && image.bgra.len() == width * height * 4,
        "The picture is incomplete"
    );
    let mut encoder = png::Encoder::new(output, image.width, image.height);
    // A window's transparency means nothing in a file.
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    let pixels = image.bgra.as_chunks::<4>().0;
    let rgb: Vec<u8> = pixels.iter().flat_map(|&[b, g, r, _]| [r, g, b]).collect();
    writer.write_image_data(&rgb)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_survive_and_no_file_is_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("New folder 🎮");
        let image = Image {
            width: 3,
            height: 2,
            bgra: (0..24).collect(),
        };
        let when = Local::now();
        let paths: Vec<_> = (0..3)
            .map(|_| save(&image, &folder, "Half: Life?", when).unwrap())
            .collect();
        let name = paths[0].file_name().unwrap().to_string_lossy();
        assert!(name.ends_with("Half Life.png"), "{name}");
        assert!(paths[2].to_string_lossy().ends_with("Life (2).png"));
        // Nothing unfinished stays behind.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        let file = io::BufReader::new(fs::File::open(&paths[1]).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut rgb = vec![0; 18];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(rgb[..6], [2, 1, 0, 6, 5, 4]);
        assert_eq!(rgb[15..], [22, 21, 20]);
    }

    #[test]
    fn a_damaged_picture_leaves_no_file() {
        let temp = tempfile::tempdir().unwrap();
        let image = Image {
            width: 3,
            height: 2,
            bgra: vec![0; 23],
        };
        assert!(save(&image, temp.path(), "Game", Local::now()).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}
