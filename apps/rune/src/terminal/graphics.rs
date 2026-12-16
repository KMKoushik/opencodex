use super::*;
use ghostty_vt::{
    alloc::{Allocator, Bytes},
    error::Result,
    kitty::graphics::*,
    render::{ImageIterator, ImageLayer, Snapshot},
};
use rune::Pixels;
use std::collections::HashMap;

const LIMIT: usize = 10 * 1024 * 1024;
struct Png;
impl DecodePng for Png {
    fn decode_png(&mut self, alloc: &Allocator, bytes: &[u8]) -> Option<DecodedImage> {
        // Reject oversized IHDR dimensions before allocating the decoded buffer.
        let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        if w == 0 || h == 0 || w.max(h) > 8192 || w as usize * h as usize > LIMIT / 4 {
            return None;
        }
        let (width, height, rgba) = rune::image::png_rgba_bytes(bytes)?;
        let mut data = Bytes::new_with_alloc(alloc, rgba.len()).ok()?;
        data.copy_from_slice(&rgba);
        Some(DecodedImage {
            width,
            height,
            data,
        })
    }
}
pub(super) struct Placement {
    pub layer: ImageLayer,
    z: i32,
    at: [f32; 2],
    size: [f32; 2],
    pixels: Pixels,
}
impl Placement {
    pub fn view(&self, above: usize) -> El {
        el().absolute(self.at[0], above as f32 * CH + self.at[1])
            .size(self.size[0], self.size[1])
            .pixels(&self.pixels)
    }
}
type Tile = (u32, u64, [u32; 4]);
pub(super) struct Images {
    positions: ImageIterator,
    generation: Option<u64>,
    visible: Arc<[Placement]>,
    tiles: HashMap<Tile, Pixels>,
}
impl Images {
    pub fn new(vt: &mut Terminal) -> Result<Option<Self>> {
        if !ghostty_vt::build_info::supports_kitty_graphics()? {
            return Ok(None);
        }
        vt.set_kitty_image_from_file_allowed(false)?
            .set_kitty_image_temp_file_dir(None)?
            .set_kitty_image_from_shared_mem_allowed(false)?
            .set_kitty_image_storage_limit(LIMIT as u64)?
            .set_apc_max_bytes_kitty(Some(LIMIT))?;
        set_png_decoder(Some(Box::new(Png)))?;
        Ok(Some(Self {
            positions: ImageIterator::new()?,
            generation: None,
            visible: Arc::default(),
            tiles: HashMap::new(),
        }))
    }
    pub fn visible(&mut self, vt: &Terminal, snapshot: &Snapshot<'_>) -> Result<Arc<[Placement]>> {
        let generation = snapshot.image_placements_generation()?;
        if self.generation == Some(generation) {
            return Ok(self.visible.clone());
        }
        // Use the same snapshot as the text. Ghostty resolves virtual runs,
        // relative placements, clipping and scrollback into viewport pixels.
        let graphics = vt.kitty_graphics()?;
        let mut it = self.positions.update(snapshot)?;
        let mut tiles = HashMap::<Tile, Pixels>::new();
        let mut out = Vec::new();
        let mut budget = LIMIT;
        for _ in 0..2048 {
            let Some(info) = it.next().transpose()? else {
                break;
            };
            if info.pixel_width == 0 || info.pixel_height == 0 {
                continue;
            }
            let crop = [
                info.source_x,
                info.source_y,
                info.source_width,
                info.source_height,
            ];
            let key = (info.image_id, info.image_generation, crop);
            let pixels = if let Some(tile) = tiles.get(&key) {
                tile.clone()
            } else {
                let area = u64::from(crop[2]) * u64::from(crop[3]);
                if area == 0 || area > (budget / 4) as u64 {
                    continue;
                }
                let tile = if let Some(tile) = self.tiles.remove(&key) {
                    tile
                } else if let Some(tile) = graphics
                    .image(info.image_id)
                    .and_then(|image| decode(&image, crop))
                {
                    tile
                } else {
                    continue;
                };
                budget -= area as usize * 4;
                tiles.insert(key, tile.clone());
                tile
            };
            let scale = CW / CW.round();
            out.push(Placement {
                layer: info.layer,
                z: info.z,
                at: [
                    info.viewport_col as f32 * CW + info.cell_offset_x as f32 * scale,
                    info.viewport_row as f32 * CH + info.cell_offset_y as f32,
                ],
                size: [info.pixel_width as f32 * scale, info.pixel_height as f32],
                pixels,
            });
            if out.len() >= 128 {
                break;
            }
        }
        self.tiles = tiles;
        out.sort_by_key(|p| (p.layer, p.z));
        self.visible = out.into();
        self.generation = Some(generation);
        Ok(self.visible.clone())
    }
}
fn decode(image: &Image<'_>, [x, y, w, h]: [u32; 4]) -> Option<Pixels> {
    let channels = match image.format().ok()? {
        ImageFormat::Rgb => 3,
        ImageFormat::Rgba => 4,
        ImageFormat::Gray => 1,
        ImageFormat::GrayAlpha => 2,
        _ => return None,
    };
    let width = image.width().ok()?;
    if x.checked_add(w)? > width || y.checked_add(h)? > image.height().ok()? || w.max(h) > 8192 {
        return None;
    }
    let data = image.data().ok()?;
    let mut buf = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = (row as usize * width as usize + x as usize).checked_mul(channels)?;
        let line = data.get(start..start.checked_add(w as usize * channels)?)?;
        if channels == 4 {
            buf.extend_from_slice(line);
            continue;
        }
        for b in line.chunks_exact(channels) {
            let rgba = match *b {
                [r, g, b] => [r, g, b, 255],
                [v, a] => [v, v, v, a],
                [v] => [v, v, v, 255],
                _ => return None,
            };
            buf.extend_from_slice(&rgba)
        }
    }
    Some(Pixels::from_rgba(w, h, buf))
}
