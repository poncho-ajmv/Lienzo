//! El archivo `.lienzo`: el dibujo con sus capas. Lo usan Guardar y la copia de
//! recuperación.
//!
//! `LIENZO1\n`, el largo de la cabecera en 4 bytes, la cabecera en JSON y un PNG
//! por capa, de abajo hacia arriba.

use crate::canvas::{self, Layer};
use ecolor::Color32;
use image::{ImageDecoder, ImageEncoder};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const EXTENSION: &str = "lienzo";
const MAGIC: &[u8; 8] = b"LIENZO1\n";

#[derive(serde::Serialize, serde::Deserialize)]
struct Header {
    w: usize,
    h: usize,
    active: usize,
    /// Sólo en la copia de recuperación: el archivo que se estaba editando.
    path: Option<String>,
    layers: Vec<Entry>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    name: String,
    visible: bool,
    opacity: u8,
    solid: bool,
    bytes: usize,
}

pub struct Project {
    pub w: usize,
    pub h: usize,
    pub active: usize,
    pub layers: Vec<Layer>,
    pub path: Option<PathBuf>,
}

pub fn is_project(path: &Path) -> bool {
    let mut head = [0; MAGIC.len()];
    File::open(path).is_ok_and(|mut f| f.read_exact(&mut head).is_ok()) && head == *MAGIC
}

impl Project {
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let mut entries = Vec::new();
        let mut images = Vec::new();
        for l in &self.layers {
            let start = images.len();
            image::codecs::png::PngEncoder::new(&mut images)
                .write_image(
                    &to_rgba(&l.px),
                    self.w as u32,
                    self.h as u32,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| e.to_string())?;
            entries.push(Entry {
                name: l.name.clone(),
                visible: l.visible,
                opacity: l.opacity,
                solid: l.solid,
                bytes: images.len() - start,
            });
        }
        let header = serde_json::to_vec(&Header {
            w: self.w,
            h: self.h,
            active: self.active,
            path: self
                .path
                .as_deref()
                .and_then(Path::to_str)
                .map(String::from),
            layers: entries,
        })
        .map_err(|e| e.to_string())?;
        File::create(path)
            .and_then(|mut f| {
                f.write_all(MAGIC)?;
                f.write_all(&(header.len() as u32).to_le_bytes())?;
                f.write_all(&header)?;
                f.write_all(&images)
            })
            .map_err(|e| e.to_string())
    }

    /// `None` si el archivo está dañado o no entra en memoria.
    pub fn read(path: &Path, max_side: usize) -> Option<Self> {
        Self::parse(&std::fs::read(path).ok()?, max_side)
    }

    fn parse(bytes: &[u8], max_side: usize) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let (len, rest) = rest.split_first_chunk::<4>()?;
        let (header, mut rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        let header: Header = serde_json::from_slice(header).ok()?;
        let (w, h, n) = (header.w, header.h, header.layers.len());
        if w == 0
            || h == 0
            || header.active >= n
            || !canvas::fits(w, h, max_side)
            || !canvas::layers_fit(w, h, n)
        {
            return None;
        }
        let mut layers = Vec::new();
        for e in header.layers {
            let (png, next) = rest.split_at_checked(e.bytes)?;
            rest = next;
            let decoder = image::codecs::png::PngDecoder::new(Cursor::new(png)).ok()?;
            if decoder.dimensions() != (w as u32, h as u32) {
                return None;
            }
            let img = image::DynamicImage::from_decoder(decoder).ok()?;
            layers.push(Layer {
                name: e.name,
                visible: e.visible,
                opacity: e.opacity.min(100),
                solid: e.solid,
                px: from_rgba(&img.to_rgba8()),
            });
        }
        Some(Self {
            w,
            h,
            active: header.active,
            layers,
            path: header.path.map(PathBuf::from),
        })
    }
}

/// Los archivos guardan el color sin multiplicar por el alfa; el lienzo sí.
pub fn to_rgba(px: &[Color32]) -> Vec<u8> {
    px.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect()
}

pub fn from_rgba(bytes: &[u8]) -> Vec<Color32> {
    let px = bytes.as_chunks::<4>().0.iter();
    px.map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a))
        .collect()
}

/// Cada cuánto se copia un dibujo con cambios.
const EVERY: Duration = Duration::from_secs(15);

/// La copia que salva el dibujo si el programa se cierra de golpe.
///
/// Cada ventana tiene `<id>.lienzo` y `<id>.lock`. El candado lo suelta el
/// sistema cuando el proceso muere, así que una copia con el candado libre es de
/// una ventana que no se cerró bien.
pub struct Recovery {
    dir: PathBuf,
    id: String,
    lock: Option<File>,
    /// La copia en curso: comprimir tarda y no puede frenar el dibujo.
    job: Option<JoinHandle<Result<(), String>>>,
    last: Instant,
    /// Qué cambio quedó copiado, y si hay un archivo que borrar.
    saved: Option<u64>,
}

impl Recovery {
    pub fn new(dir: PathBuf) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            dir,
            id: format!("{}-{}", now.as_millis(), std::process::id()),
            lock: None,
            job: None,
            last: Instant::now(),
            saved: None,
        }
    }

    fn file(&self, ext: &str) -> PathBuf {
        self.dir.join(format!("{}.{ext}", self.id))
    }

    /// Toma una copia huérfana, si hay. Desde acá es de esta ventana: ninguna
    /// otra la va a ofrecer mientras se decide.
    pub fn adopt(&mut self) -> Option<PathBuf> {
        for entry in std::fs::read_dir(&self.dir).ok()?.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != EXTENSION) {
                continue;
            }
            let Ok(lock) = File::create(path.with_extension("lock")) else {
                continue;
            };
            if lock.try_lock().is_ok() {
                self.id = path.file_stem()?.to_string_lossy().into_owned();
                self.lock = Some(lock);
                self.saved = Some(0);
                return Some(path);
            }
        }
        None
    }

    /// Si toca copiar el estado `rev`.
    pub fn due(&mut self, rev: u64) -> bool {
        self.finish(false);
        self.job.is_none() && self.saved != Some(rev) && self.last.elapsed() >= EVERY
    }

    pub fn save(&mut self, rev: u64, project: Project) {
        self.last = Instant::now();
        if self.lock.is_none() {
            let _ = std::fs::create_dir_all(&self.dir);
            self.lock = File::create(self.file("lock"))
                .ok()
                .filter(|f| f.try_lock().is_ok());
        }
        // Sin candado otra ventana la tomaría por huérfana.
        if self.lock.is_none() {
            return;
        }
        self.saved = Some(rev);
        let (tmp, dest) = (self.file("tmp"), self.file(EXTENSION));
        self.job = Some(std::thread::spawn(move || {
            project.write(&tmp)?;
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())
        }));
    }

    /// Recoge la copia en curso si terminó, o la espera.
    fn finish(&mut self, wait: bool) {
        if let Some(job) = self.job.take_if(|j| wait || j.is_finished()) {
            if !matches!(job.join(), Ok(Ok(()))) {
                self.saved = None; // se reintenta en la próxima vuelta
            }
        }
    }

    /// El dibujo está a salvo: la copia sobra. Con `wait`, espera la que esté en
    /// curso; sin él, si hay una se borra en otra vuelta.
    pub fn clear(&mut self, wait: bool) {
        self.finish(wait);
        if self.job.is_some() || self.lock.is_none() {
            return;
        }
        let _ = std::fs::remove_file(self.file(EXTENSION));
        let _ = std::fs::remove_file(self.file("tmp"));
        // Windows no borra un archivo abierto.
        self.lock = None;
        let _ = std::fs::remove_file(self.file("lock"));
        self.saved = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn muestra() -> Project {
        let capa = |name: &str, solid, px| Layer {
            name: name.into(),
            visible: true,
            opacity: 60,
            solid,
            px,
        };
        let mut arriba = vec![Color32::TRANSPARENT; 6];
        arriba[2] = Color32::RED;
        Project {
            w: 3,
            h: 2,
            active: 1,
            layers: vec![
                capa("", true, vec![Color32::WHITE; 6]),
                capa("Capa «ñ»", false, arriba),
            ],
            path: Some("dibujo.png".into()),
        }
    }

    fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lienzo-proy-{}-{nombre}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn el_proyecto_vuelve_igual_y_uno_danado_se_rechaza() {
        let dir = carpeta("ida");
        let f = dir.join("a.lienzo");
        let p = muestra();
        p.write(&f).unwrap();
        assert!(is_project(&f));
        let q = Project::read(&f, 3).unwrap();
        assert_eq!((q.w, q.h, q.active, &q.path), (3, 2, 1, &p.path));
        assert_eq!(q.layers, p.layers);
        assert!(Project::read(&f, 2).is_none(), "no comprobó el tamaño");

        let bytes = std::fs::read(&f).unwrap();
        for n in 0..bytes.len() {
            assert!(Project::parse(&bytes[..n], 100).is_none(), "cortado en {n}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn la_copia_se_ofrece_solo_si_su_ventana_murio() {
        let dir = carpeta("rescate");
        let mut viva = Recovery::new(dir.clone());
        viva.save(7, muestra());
        viva.finish(true);
        let mut otra = Recovery::new(dir.clone());
        assert!(otra.adopt().is_none(), "ofreció la de una ventana abierta");

        drop(viva); // morir suelta el candado y deja la copia
        let f = otra.adopt().expect("no encontró la copia");
        assert_eq!(Project::read(&f, 100).unwrap().layers, muestra().layers);
        assert!(Recovery::new(dir.clone()).adopt().is_none());

        otra.clear(true);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
