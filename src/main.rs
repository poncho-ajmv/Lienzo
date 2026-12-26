#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Lienzo — un clon de Paint de Windows 10, en Rust.
//!
//! Este archivo es la capa de aplicación: ventana, textura, teclado, archivos y
//! portapapeles. La lógica de verdad vive debajo y no sabe que egui existe:
//! `canvas` (píxeles e historial), `shapes` (formas y pinceles) y `doc`
//! (herramientas). Esos tres se testean con `cargo test`, sin ventana.

mod canvas;
mod doc;
mod lang;
mod project;
mod shapes;
mod text;
mod theme;
mod ui;

use doc::{Doc, Tool};
use ecolor::Color32;
use egui::{vec2, Pos2, Sense};
use image::metadata::Orientation;
use image::ImageDecoder;
use std::path::Path;
use text::TextBox;
use theme::Theme;
use ui::{Cmd, Ico, Icon, Tab, UiIn};

/// Presets de zoom para los menús de los chromes. El control de la barra de
/// estado también acepta cualquier porcentaje dentro de los mismos límites.
const ZOOMS: [f32; 11] = [0.125, 0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
const MIN_ZOOM: f32 = 0.125;
const MAX_ZOOM: f32 = 8.0;
const DEFAULT_ZOOM_STEP: f32 = 0.25;
const ZOOM_STEP_EDIT_ID: &str = "zoom_step_edit";
/// Se obtiene al compilar desde Cargo.toml. Es la única fuente de verdad para
/// el ejecutable, los metadatos y el diálogo Acerca de.
const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");

fn default_zoom_step() -> f32 {
    DEFAULT_ZOOM_STEP
}

/// Sube o baja el zoom con el salto elegido por el usuario y no deja que la
/// vista se vuelva ilegible ni consuma memoria con escalas desproporcionadas.
fn zoom_adjust(zoom: f32, step: f32, direction: f32) -> f32 {
    let step = step.clamp(0.01, MAX_ZOOM - MIN_ZOOM);
    (zoom + step * direction.signum()).clamp(MIN_ZOOM, MAX_ZOOM)
}

fn zoom_step_from_percent(text: &str) -> Option<f32> {
    let percent = text.trim().replace(',', ".").parse::<f32>().ok()?;
    percent
        .is_finite()
        .then(|| (percent / 100.0).clamp(0.01, MAX_ZOOM - MIN_ZOOM))
}

/// Dirección de un gesto de zoom sin el suavizado de la rueda de egui.
///
/// El suavizado repite una sola muesca durante varios frames; para niveles
/// discretos como los de Paint necesitamos leer el evento original una vez.
fn zoom_event_direction(event: &egui::Event) -> f32 {
    match event {
        egui::Event::MouseWheel {
            delta, modifiers, ..
        } if modifiers.ctrl || modifiers.command => delta.x + delta.y,
        egui::Event::Zoom(factor) => factor - 1.0,
        _ => 0.0,
    }
}

/// `egui-winit` consume la pulsación de Ctrl+V antes de que llegue a la app.
/// En Windows consultamos las teclas directamente, sin otra dependencia.
#[cfg(target_os = "windows")]
fn system_paste_keys_down() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
    }

    const VK_CONTROL: i32 = 0x11;
    const VK_V: i32 = 0x56;
    let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL) };
    let v = unsafe { GetAsyncKeyState(VK_V) };
    // El bit alto significa "sigue presionada"; el bajo captura macros del
    // mouse que presionan y sueltan todo antes del siguiente frame.
    ctrl != 0 && v != 0
}

#[cfg(not(target_os = "windows"))]
fn system_paste_keys_down() -> bool {
    false
}

/// `refocused`: la ventana acaba de recuperar el foco, así que la pulsación que
/// recuerda Windows pudo ser para otra aplicación.
fn is_system_paste_pressed(
    focused: bool,
    refocused: bool,
    keys_down: bool,
    keys_were_down: bool,
) -> bool {
    focused && !refocused && keys_down && !keys_were_down
}

/// Cursor que representa los ejes que modifica cada tirador del lienzo.
fn canvas_resize_cursor(horizontal: bool, vertical: bool) -> egui::CursorIcon {
    match (horizontal, vertical) {
        (true, true) => egui::CursorIcon::ResizeNwSe,
        (true, false) => egui::CursorIcon::ResizeHorizontal,
        (false, true) => egui::CursorIcon::ResizeVertical,
        (false, false) => unreachable!("un tirador debe cambiar al menos un eje"),
    }
}

fn open_system_viewer(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let child = std::process::Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let child = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:LIENZO_PRINT_FILE",
        ])
        .env("LIENZO_PRINT_FILE", path)
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let child = std::process::Command::new("xdg-open").arg(path).spawn();
    child.map(|_| ())
}

fn send_to_system_printer(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:LIENZO_PRINT_FILE -Verb Print",
        ])
        .env("LIENZO_PRINT_FILE", path)
        .status();
    #[cfg(not(target_os = "windows"))]
    let status = std::process::Command::new("lp").arg(path).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(std::io::Error::other(format!(
            "el servicio terminó con {s}"
        ))),
        Err(e) => Err(e),
    }
}

/// Los tamaños de lienzo que se ofrecen al crear un dibujo. Sin esto hay que
/// crear, ir a Propiedades y escribir dos números para cada formato común.
const PRESETS: [(&str, usize, usize); 5] = [
    ("Full HD", 1920, 1080),
    ("Cuadrado", 1080, 1080),
    ("Historia", 1080, 1920),
    ("A4 a 150 ppp", 1240, 1754),
    ("HD", 1280, 720),
];

/// Qué muestra el panel derecho del menú Archivo. Cambia según el comando que
/// tengas encima: Paint desperdicia esa mitad en una lista fija de recientes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Pane {
    #[default]
    Recent,
    New,
    Export,
    Settings,
}

#[derive(Clone, Debug)]
enum PendingAction {
    New(usize, usize),
    Open(std::path::PathBuf),
    Exit,
}

/// Lo que sobrevive a cerrar el programa.
///
/// El tema se guarda **por nombre y no por índice**: el índice se corre en
/// cuanto se agrega un tema, y quien vuelve a abrir se encuentra con otro.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Ajustes {
    tema: String,
    idioma: String,
    color1: [u8; 3],
    color2: [u8; 3],
    personalizados: Vec<Option<[u8; 3]>>,
    #[serde(default = "default_zoom_step")]
    paso_zoom: f32,
}

/// La clave del almacén de eframe.
const AJUSTES: &str = "lienzo";

/// Los 48 colores básicos del diálogo de color de Windows, en su orden.
const BASIC_COLORS: [[u8; 3]; 48] = [
    [0xff, 0x80, 0x80],
    [0xff, 0xff, 0x80],
    [0x80, 0xff, 0x80],
    [0x00, 0xff, 0x80],
    [0x80, 0xff, 0xff],
    [0x00, 0x80, 0xff],
    [0xff, 0x80, 0xc0],
    [0xff, 0x80, 0xff],
    [0xff, 0x00, 0x00],
    [0xff, 0xff, 0x00],
    [0x80, 0xff, 0x00],
    [0x00, 0xff, 0x40],
    [0x00, 0xff, 0xff],
    [0x00, 0x80, 0xc0],
    [0x80, 0x80, 0xc0],
    [0xff, 0x00, 0xff],
    [0x80, 0x40, 0x40],
    [0xff, 0x80, 0x40],
    [0x00, 0xff, 0x00],
    [0x00, 0x80, 0x80],
    [0x00, 0x40, 0x80],
    [0x80, 0x80, 0xff],
    [0x80, 0x00, 0x40],
    [0xff, 0x00, 0x80],
    [0x80, 0x00, 0x00],
    [0xff, 0x80, 0x00],
    [0x00, 0x80, 0x00],
    [0x00, 0x80, 0x40],
    [0x00, 0x00, 0xff],
    [0x00, 0x00, 0xa0],
    [0x80, 0x00, 0x80],
    [0x80, 0x00, 0xff],
    [0x40, 0x00, 0x00],
    [0x80, 0x40, 0x00],
    [0x00, 0x40, 0x00],
    [0x00, 0x40, 0x40],
    [0x00, 0x00, 0x80],
    [0x00, 0x00, 0x40],
    [0x40, 0x00, 0x40],
    [0x40, 0x00, 0x80],
    [0x00, 0x00, 0x00],
    [0x80, 0x80, 0x00],
    [0x80, 0x80, 0x40],
    [0x80, 0x80, 0x80],
    [0x40, 0x80, 0x80],
    [0xc0, 0xc0, 0xc0],
    [0x40, 0x00, 0x40],
    [0xff, 0xff, 0xff],
];

/// Un color con alfa, compuesto sobre blanco.
fn opaque_rgba(p: &[u8]) -> Color32 {
    let a = p[3] as u16;
    let mix = |c: u8| ((c as u16 * a + 255 * (255 - a) + 127) / 255) as u8;
    Color32::from_rgb(mix(p[0]), mix(p[1]), mix(p[2]))
}

/// Los formatos que se abren y se guardan. La primera extensión de cada uno es
/// la que propone el diálogo.
const FORMATS: [(&str, &[&str]); 9] = [
    ("PNG", &["png"]),
    ("JPEG", &["jpg", "jpeg", "jfif"]),
    ("WebP", &["webp"]),
    ("Mapa de bits", &["bmp"]),
    ("GIF", &["gif"]),
    ("TIFF", &["tif", "tiff"]),
    ("ICO", &["ico"]),
    ("TGA", &["tga"]),
    ("PPM", &["ppm"]),
];

fn open_dialog() -> rfd::FileDialog {
    let all: Vec<&str> = FORMATS.iter().flat_map(|f| f.1).copied().collect();
    rfd::FileDialog::new().add_filter(lang::t("Imágenes"), &all)
}

/// Con `layers` ofrece también el formato que las conserva, y primero si hay más
/// de una: el diálogo arranca con el primer filtro.
fn save_dialog(stem: &str, layers: usize) -> Option<std::path::PathBuf> {
    let project = [("Lienzo", &[project::EXTENSION][..])];
    let formats: Vec<_> = match layers {
        0 => FORMATS.to_vec(),
        1 => FORMATS.into_iter().chain(project).collect(),
        _ => project.into_iter().chain(FORMATS).collect(),
    };
    let mut dialog = rfd::FileDialog::new().set_file_name(format!("{stem}.{}", formats[0].1[0]));
    for (name, extensions) in formats {
        dialog = dialog.add_filter(lang::t(name), extensions);
    }
    dialog.save_file().map(with_extension)
}

/// Un nombre sin una extensión conocida se guarda como PNG. Si ese archivo ya
/// existe queda como estaba y falla al guardar: el diálogo no preguntó por él.
fn with_extension(path: std::path::PathBuf) -> std::path::PathBuf {
    if is_project_name(&path)
        || image::ImageFormat::from_path(&path).is_ok_and(|f| f.writing_enabled())
    {
        return path;
    }
    let mut name = path.clone().into_os_string();
    name.push(".png");
    let png = std::path::PathBuf::from(name);
    if png.exists() {
        path
    } else {
        png
    }
}

/// Abre una imagen ya derecha: las cámaras guardan el giro como un dato aparte.
/// El tamaño se comprueba antes de decodificar.
fn read_image(path: &Path, max_side: usize) -> Result<(usize, usize, Vec<Color32>), String> {
    let mut decoder = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if !canvas::fits(w as usize, h as usize, max_side) {
        return Err(too_big(w as usize, h as usize));
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    let rgba = img.to_rgba8();
    let px = project::from_rgba(&rgba);
    Ok((rgba.width() as usize, rgba.height() as usize, px))
}

fn too_big(w: usize, h: usize) -> String {
    format!(
        "{} ({w} × {h} px)",
        lang::t("La imagen es demasiado grande")
    )
}

/// Guarda una imagen en el formato de su extensión. Los que no tienen
/// transparencia se componen sobre blanco.
fn write_image(img: &image::RgbaImage, path: &Path) -> Result<(), String> {
    use image::ImageFormat as F;
    let format = F::from_path(path).map_err(|e| e.to_string())?;
    if format == F::Ico && img.width().max(img.height()) > 256 {
        return Err(lang::t("El formato ICO admite hasta 256 × 256 px").into());
    }
    let alpha = matches!(format, F::Png | F::WebP | F::Tiff | F::Tga | F::Gif)
        && img.pixels().any(|p| p[3] < 255);
    write_file(path, |tmp| {
        // El decodificador de ICO sólo acepta RGBA; el de JPEG, sólo RGB.
        if alpha || format == F::Ico {
            return img.save_with_format(tmp, format).map_err(|e| e.to_string());
        }
        let img = on_white(img);
        // La calidad de fábrica, 75, ensucia los bordes de un dibujo.
        let saved = if format == F::Jpeg {
            std::fs::File::create(tmp)
                .map_err(image::ImageError::IoError)
                .and_then(|file| {
                    let mut file = std::io::BufWriter::new(file);
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 95)
                        .encode_image(&img)?;
                    std::io::Write::flush(&mut file).map_err(image::ImageError::IoError)
                })
        } else {
            img.save_with_format(tmp, format)
        };
        saved.map_err(|e| e.to_string())
    })
}

fn on_white(img: &image::RgbaImage) -> image::RgbImage {
    image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let c = opaque_rgba(&img.get_pixel(x, y).0);
        image::Rgb([c.r(), c.g(), c.b()])
    })
}

/// Escribe en un archivo temporal y recién después reemplaza el destino: si algo
/// falla a mitad de camino, el archivo anterior sigue intacto.
fn write_file(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    // Un enlace simbólico se conserva: se reemplaza el archivo al que apunta.
    let dest = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if dest.exists() {
        // `rename` podría pisar un archivo de sólo lectura; abrirlo lo impide.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&dest)
            .map_err(|e| e.to_string())?;
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(dest.file_name().unwrap_or_default());
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = dest.with_file_name(name);

    let result = write(&tmp).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(&dest) {
            std::fs::set_permissions(&tmp, meta.permissions()).map_err(|e| e.to_string())?;
        }
        let file = std::fs::OpenOptions::new().write(true).open(&tmp);
        file.and_then(|f| f.sync_all())
            .and_then(|()| std::fs::rename(&tmp, &dest))
            .map_err(|e| e.to_string())
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn is_project_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(project::EXTENSION))
}

/// Una muestra de color. `None` es un hueco libre de los personalizados: va
/// con borde punteado, porque con borde sólido parece un botón blanco.
fn swatch(ui: &mut egui::Ui, theme: &Theme, c: Option<Color32>, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 19.0), Sense::click());
    match c {
        Some(c) => {
            ui.painter().rect_filled(rect, 0.0, c);
            ui.painter().rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                egui::StrokeKind::Inside,
            );
        }
        None => {
            ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
            // Punteado a mano: `rect_stroke` no tiene borde discontinuo.
            let d = egui::Stroke::new(1.0, Color32::from(theme.border_strong));
            let mut x = rect.left();
            while x < rect.right() {
                let x2 = (x + 2.0).min(rect.right());
                ui.painter()
                    .line_segment([Pos2::new(x, rect.top()), Pos2::new(x2, rect.top())], d);
                ui.painter().line_segment(
                    [Pos2::new(x, rect.bottom()), Pos2::new(x2, rect.bottom())],
                    d,
                );
                x += 4.0;
            }
            let mut y = rect.top();
            while y < rect.bottom() {
                let y2 = (y + 2.0).min(rect.bottom());
                ui.painter()
                    .line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.left(), y2)], d);
                ui.painter()
                    .line_segment([Pos2::new(rect.right(), y), Pos2::new(rect.right(), y2)], d);
                y += 4.0;
            }
        }
    }
    if selected {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            0.0,
            egui::Stroke::new(2.0, Color32::from(theme.accent)),
            egui::StrokeKind::Outside,
        );
    } else if resp.hovered() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            0.0,
            egui::Stroke::new(1.0, Color32::from(theme.text_dim)),
            egui::StrokeKind::Outside,
        );
    }
    resp.clicked()
}

/// Etiqueta de sección: chica y atenuada, para que no compita con el contenido.
fn caption(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(theme.font_size - 1.0)
            .color(Color32::from(theme.text_dim)),
    );
    ui.add_space(4.0);
}

/// El lienzo con el que abre Paint de Windows 10 en una pantalla de 1080p.
const DEFAULT_W: usize = 1152;
const DEFAULT_H: usize = 648;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 860.0])
            .with_min_inner_size([640.0, 480.0])
            // Explícitos: la franja negra de arriba era la zona de la barra de
            // título de macOS sin pintar. `clear_color` no llega ahí porque no
            // es área de egui.
            .with_decorations(true)
            .with_transparent(false)
            .with_titlebar_shown(true)
            .with_title_shown(true)
            .with_fullsize_content_view(false)
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icons/lienzo.png"))
                    .expect("el logo de Lienzo debe ser un PNG válido"),
            )
            .with_title("Sin título - Lienzo"),
        // El valor predeterminado restaura el último tamaño, incluso uno muy
        // pequeño. Lienzo debe iniciar siempre con el tamaño definido arriba.
        persist_window: false,
        ..Default::default()
    };
    let start = |cc: &eframe::CreationContext<'_>| {
        let mut app = App::new(cc);
        app.startup = std::env::args_os().nth(1).map(Into::into);
        app.recovery = recovery_dir().map(project::Recovery::new);
        // Si vino a abrir un archivo, lo pendiente se ofrece la próxima vez.
        if app.startup.is_none() {
            app.found = app.recovery.as_mut().and_then(|r| r.adopt());
        }
        app
    };
    eframe::run_native(
        "Lienzo",
        options,
        Box::new(move |cc| Ok(Box::new(start(cc)))),
    )
}

fn recovery_dir() -> Option<std::path::PathBuf> {
    eframe::storage_dir("Lienzo").map(|d| d.join("recovery"))
}

fn file_label(path: Option<&Path>) -> String {
    path.and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| lang::t("Sin título").into())
}

/// El fondo no lleva nombre propio: así cambia con el idioma.
fn layer_label(name: &str) -> &str {
    if name.is_empty() {
        lang::t("Fondo")
    } else {
        name
    }
}

/// Una pregunta con tres respuestas, que bloquea lo demás. Cerrarla es elegir la
/// última.
fn question(
    ctx: &egui::Context,
    theme: &Theme,
    title: &str,
    text: &str,
    [a, b, c]: [&str; 3],
) -> Option<usize> {
    const W: f32 = 360.0;
    let mut choice = None;
    egui::Modal::new(egui::Id::new(title))
        .frame(ui::dialog_frame(theme))
        .show(ctx, |ui| {
            ui.set_width(W);
            if ui::dialog_header(ui, theme, W, title) {
                choice = Some(2);
            }
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.set_width(W - 32.0);
                    ui.label(text);
                });
                ui.add_space(16.0);
            });
            ui.add_space(18.0);
            let buttons = [(a, true), (b, false), (c, false)];
            if let Some(i) = ui::dialog_footer_buttons(ui, theme, W, &buttons) {
                choice = Some(i);
            }
        });
    choice
}

#[derive(Default)]
struct Dialogs {
    resize: bool,
    properties: bool,
    color: bool,
    about: bool,
    file_menu: bool,
    qat_menu: bool,
    paste_menu: bool,
    outline_menu: bool,
    fill_menu: bool,
    rotate_menu: bool,
    size_menu: bool,
    theme_menu: bool,
    brushes: bool,
    select_menu: bool,
    /// Campos del diálogo Cambiar tamaño y sesgar.
    by_percent: bool,
    keep_ratio: bool,
    rw: f32,
    rh: f32,
    skew_x: f32,
    skew_y: f32,
    /// Ancho y alto del diálogo Propiedades. Tienen que persistir entre frames:
    /// `DragValue` no guarda estado propio, así que re-leerlos del lienzo en
    /// cada frame descartaba lo que el usuario acababa de escribir.
    pw: f32,
    ph: f32,
    /// Campos del editor de color: matiz, saturación y valor en 0..1.
    hsv: [f32; 3],
}

impl Dialogs {
    /// Los catorce emergentes en un solo lugar. Antes la lista estaba escrita a
    /// mano en el guardia de atajos, así que un menú nuevo nacía sin Escape y
    /// sin bloquear los atajos hasta que alguien se acordaba de agregarlo.
    fn popups(&mut self) -> [&mut bool; 14] {
        [
            &mut self.resize,
            &mut self.properties,
            &mut self.color,
            &mut self.about,
            &mut self.file_menu,
            &mut self.qat_menu,
            &mut self.paste_menu,
            &mut self.outline_menu,
            &mut self.fill_menu,
            &mut self.rotate_menu,
            &mut self.size_menu,
            &mut self.theme_menu,
            &mut self.brushes,
            &mut self.select_menu,
        ]
    }

    fn any_open(&mut self) -> bool {
        self.popups().iter().any(|f| **f)
    }

    /// Cierra todo lo abierto. Devuelve si había algo que cerrar.
    fn close_all(&mut self) -> bool {
        let mut any = false;
        for f in self.popups() {
            any |= *f;
            *f = false;
        }
        any
    }
}

struct App {
    doc: Doc,
    themes: Vec<Theme>,
    theme_idx: usize,
    /// La textura del lienzo. Se crea una vez y después sólo se actualizan los
    /// rectángulos sucios: una subida completa asigna una textura de GPU nueva
    /// en cada llamada, que a 60 fps es medio giga por segundo de basura.
    tex: Option<egui::TextureHandle>,
    checker: Option<egui::TextureHandle>,
    /// Textura aparte para la selección flotante, que ya no está en el lienzo.
    sel_tex: Option<egui::TextureHandle>,
    sel_dirty: bool,
    /// Si el trazo actual empezó sobre el lienzo.
    drawing: bool,
    /// Zoom real del lienzo. No se limita a los presets: el campo de la barra
    /// de estado puede recibir, por ejemplo, 137%.
    zoom: f32,
    /// Salto de los botones ± y de la lupa, expresado como escala (0.25 = 25%).
    zoom_step: f32,
    /// Texto del paso de zoom mientras el usuario lo edita con el teclado.
    zoom_step_text: String,
    path: Option<std::path::PathBuf>,
    dialogs: Dialogs,
    show_grid: bool,
    show_rulers: bool,
    show_status: bool,
    show_thumbnail: bool,
    show_layers: bool,
    tab: Tab,
    fullscreen: bool,
    /// Vista de concentración: deja solamente el área de trabajo sin cambiar el
    /// estado de pantalla completa de la ventana.
    canvas_only: bool,
    /// Qué botones muestra la barra de acceso rápido, en el orden de `ALL_QAT`.
    qat: [bool; ui::ALL_QAT.len()],
    qat_below: bool,
    ribbon_min: bool,
    /// Dónde quedó el bitmap en pantalla este frame. El cuadro de texto se
    /// posiciona contra esto y no contra el panel: el lienzo vive dentro de un
    /// área con scroll, así que el panel no dice dónde está de verdad.
    canvas_rect: egui::Rect,
    /// Toda la zona de trabajo, incluido el gris alrededor del bitmap. El zoom
    /// por rueda responde en esta área y no sólo encima de los píxeles blancos.
    canvas_view_rect: egui::Rect,
    /// Dónde colgar el menú que se acaba de abrir.
    menu_anchor: Pos2,
    /// Las nueve muestras de pincel, pintadas una vez con el motor de verdad.
    brush_tex: Option<egui::TextureHandle>,
    /// Las siete muestras de contorno. Se rehacen si cambia el Color 1, porque
    /// el original las dibuja con el color elegido.
    stroke_tex: Option<egui::TextureHandle>,
    stroke_tex_color: Color32,
    /// El campo de matiz por saturación del editor de color. Nunca cambia,
    /// así que se genera una vez.
    hs_tex: Option<egui::TextureHandle>,
    /// Los últimos archivos abiertos o guardados, el más nuevo primero.
    recent: Vec<std::path::PathBuf>,
    /// Qué muestra el panel derecho del menú Archivo.
    pane: Pane,
    /// Escala del exportado, en porcentaje.
    export_scale: u32,
    /// Los dieciséis huecos de colores personalizados del diálogo.
    custom_colors: [Option<Color32>; 16],
    /// Índice del idioma en `lang::LANGS`. La traducción vive en un global,
    /// pero el que se guarda en los ajustes es este.
    lang_idx: usize,
    /// Tamaño en curso mientras se arrastra un tirador del lienzo.
    resizing: Option<(usize, usize)>,
    /// Cuadro de texto flotante de la herramienta Texto.
    /// El cuadro de texto abierto, si hay uno. Mientras vive no tocó un solo
    /// píxel: recién al confirmar se vuelca al lienzo.
    text_box: Option<TextBox>,
    /// Qué se está arrastrando del cuadro, desde dónde, y cómo estaba.
    t_grab: Option<TGrab>,
    t_from: (f32, f32),
    t_orig: (f32, f32, f32, f32),
    /// Cuál de los dos colores recibe lo que se elija en la paleta.
    picking_c1: bool,
    pending_action: Option<PendingAction>,
    /// El archivo que se pidió abrir al arrancar.
    startup: Option<std::path::PathBuf>,
    /// Sin esto —en las pruebas— no se guardan copias.
    recovery: Option<project::Recovery>,
    /// Un dibujo por recuperar, mientras se decide.
    found: Option<std::path::PathBuf>,
    /// Ya se eligió guardar en `path`, aunque ese formato una las capas.
    flat_ok: bool,
    allow_close: bool,
    paste_keys_down: bool,
    /// El último mensaje para el usuario.
    status: String,
    /// Coordenadas del puntero, o el tamaño mientras se arrastra un tirador.
    /// Aparte de `status`: cambian en cada frame y taparían los errores.
    position: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // eframe restaura su memoria antes de crear la aplicación. Guardar esa
        // memoria transitoria entre versiones puede reabrir menús o paneles con
        // geometría vieja y dejar la interfaz desacomodada. Las preferencias de
        // Lienzo se restauran abajo desde `Ajustes`, por lo que se conservan
        // tema, idioma y colores sin arrastrar el estado visual de egui.
        cc.egui_ctx
            .memory_mut(|memory| *memory = egui::Memory::default());
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(640.0, 480.0)));
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(1280.0, 860.0)));
        let themes = theme::load_all();
        let mut app = Self {
            doc: Doc::new(DEFAULT_W, DEFAULT_H),
            themes,
            theme_idx: 0,
            tex: None,
            checker: None,
            sel_tex: None,
            sel_dirty: false,
            drawing: false,
            zoom: 1.0,
            zoom_step: DEFAULT_ZOOM_STEP,
            zoom_step_text: format!("{:.0}", DEFAULT_ZOOM_STEP * 100.0),
            path: None,
            dialogs: Dialogs {
                keep_ratio: true,
                by_percent: true,
                rw: 100.0,
                rh: 100.0,
                ..Default::default()
            },
            show_grid: false,
            show_rulers: false,
            show_status: true,
            show_thumbnail: false,
            show_layers: false,
            tab: Tab::Home,
            fullscreen: false,
            canvas_only: false,
            // Los mismos tres que trae Paint de fábrica: guardar, deshacer, rehacer.
            qat: [false, false, true, false, false, true, true],
            qat_below: false,
            ribbon_min: false,
            canvas_rect: egui::Rect::ZERO,
            canvas_view_rect: egui::Rect::ZERO,
            menu_anchor: Pos2::ZERO,
            brush_tex: None,
            stroke_tex: None,
            stroke_tex_color: Color32::BLACK,
            hs_tex: None,
            recent: Vec::new(),
            pane: Pane::Recent,
            export_scale: 100,
            custom_colors: [None; 16],
            lang_idx: 0,
            resizing: None,
            text_box: None,
            t_grab: None,
            t_from: (0.0, 0.0),
            t_orig: (0.0, 0.0, 0.0, 0.0),
            picking_c1: true,
            pending_action: None,
            startup: None,
            recovery: None,
            found: None,
            flat_ok: false,
            allow_close: false,
            paste_keys_down: false,
            status: String::new(),
            position: String::new(),
        };
        // Lo guardado pisa los valores de fábrica, antes de instalar el estilo.
        if let Some(st) = cc.storage {
            if let Some(a) = eframe::get_value::<Ajustes>(st, AJUSTES) {
                if let Some(i) = app.themes.iter().position(|t| t.name == a.tema) {
                    app.theme_idx = i;
                }
                if !a.idioma.is_empty() {
                    app.lang_idx = lang::index_of(&a.idioma);
                    lang::set(app.lang_idx);
                }
                let c = |v: [u8; 3]| Color32::from_rgb(v[0], v[1], v[2]);
                app.doc.color1 = c(a.color1);
                app.doc.color2 = c(a.color2);
                for (slot, saved) in app.custom_colors.iter_mut().zip(a.personalizados) {
                    *slot = saved.map(c);
                }
                if a.paso_zoom.is_finite() {
                    app.zoom_step = a.paso_zoom.clamp(0.01, MAX_ZOOM - MIN_ZOOM);
                    app.zoom_step_text = format!("{:.0}", app.zoom_step * 100.0);
                }
            }
        }

        app.install_style(&cc.egui_ctx);
        // egui se queda con Ctrl + y Ctrl − para escalar *toda* la interfaz,
        // como un navegador. En un editor de imágenes esas teclas son del
        // lienzo, así que le sacamos el atajo.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        app
    }

    /// egui no tiene `Context::set_style`: guarda un estilo por modo claro y
    /// otro por oscuro. Nuestro tema ya decide cuál es, así que se instala en
    /// los dos slots para que el conmutador del sistema no lo pise.
    fn install_style(&self, ctx: &egui::Context) {
        let style = self.theme().to_style();
        ctx.all_styles_mut(|s| *s = style.clone());
    }

    fn theme(&self) -> &Theme {
        &self.themes[self.theme_idx.min(self.themes.len() - 1)]
    }

    fn zoom(&self) -> f32 {
        self.zoom
    }

    fn adjust_zoom(&mut self, direction: f32) {
        self.zoom = zoom_adjust(self.zoom, self.zoom_step, direction);
    }

    fn title(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| lang::t("Sin título").into());
        let star = if self.doc.canvas.dirty_file { "*" } else { "" };
        format!("{star}{name} - Lienzo")
    }

    // -------------------------------------------------------------- textura

    fn sync_texture(&mut self, ctx: &egui::Context) {
        let (w, h) = (self.doc.canvas.w, self.doc.canvas.h);
        let stale = self.tex.as_ref().is_none_or(|t| t.size() != [w, h]);
        self.checker.get_or_insert_with(|| {
            let (a, b) = (Color32::WHITE, Color32::from_gray(222));
            let img = egui::ColorImage::new([2, 2], vec![a, b, b, a]);
            let repeat = egui::TextureOptions {
                wrap_mode: egui::TextureWrapMode::Repeat,
                ..egui::TextureOptions::NEAREST
            };
            ctx.load_texture("damero", img, repeat)
        });

        if stale {
            let img = egui::ColorImage::new([w, h], self.doc.canvas.flatten());
            self.tex = Some(ctx.load_texture("lienzo", img, egui::TextureOptions::NEAREST));
            self.doc.canvas.take_upload();
            return;
        }

        // Sólo la zona sucia. Es el mismo rectángulo que alimenta el historial:
        // una sola cuenta sirve para las dos cosas.
        if let Some(r) = self.doc.canvas.take_upload() {
            let sub = self.doc.canvas.composite(r);
            let img = egui::ColorImage::new([r.w, r.h], sub);
            if let Some(t) = self.tex.as_mut() {
                t.set_partial([r.x, r.y], img, egui::TextureOptions::NEAREST);
            }
        }
    }

    /// El damero que se ve por los huecos del dibujo.
    fn paint_checker(&self, ui: &egui::Ui, rect: egui::Rect) {
        if let Some(t) = &self.checker {
            let uv = egui::Rect::from_min_size(Pos2::ZERO, rect.size() / 16.0);
            ui.painter().image(t.id(), rect, uv, Color32::WHITE);
        }
    }

    fn sync_sel_texture(&mut self, ctx: &egui::Context) {
        let Some(sel) = &self.doc.sel else {
            self.sel_tex = None;
            return;
        };
        let size = [sel.r.w, sel.r.h];
        let stale = self.sel_dirty || self.sel_tex.as_ref().is_none_or(|t| t.size() != size);
        // Estirar cambia `r` sin tocar `px`; el tamaño distinto es justo lo que
        // hace que se rehaga la textura, así que no hace falta nada más.
        if sel.px.is_none() {
            self.sel_tex = None;
        } else if stale {
            let img = egui::ColorImage::new(size, sel.pixels().unwrap_or_default());
            self.sel_tex = Some(ctx.load_texture("seleccion", img, egui::TextureOptions::NEAREST));
            self.sel_dirty = false;
            // Mover lo que flota también es un cambio para la copia de recuperación.
            self.doc.canvas.rev += 1;
        }
    }

    /// Pinta las nueve muestras con el motor de pinceles de verdad y las sube
    /// como una sola textura en tira. Es la única forma honesta de previsualizar
    /// un pincel: se ve exactamente lo que va a hacer.
    fn build_brush_previews(&mut self, ctx: &egui::Context) {
        if self.brush_tex.is_some() {
            return;
        }
        const T: usize = 34;
        let n = shapes::ALL_BRUSHES.len();
        let mut c = canvas::Canvas::new(T, T * n);
        let mut rng = shapes::Rng::new();
        for (i, b) in shapes::ALL_BRUSHES.iter().enumerate() {
            let y = (i * T) as f32;
            // Una curva corta, como la muestra del original.
            let pts = [
                (5.0, y + 24.0),
                (12.0, y + 11.0),
                (21.0, y + 22.0),
                (29.0, y + 9.0),
            ];
            for w in pts.windows(2) {
                shapes::brush_stroke(&mut c, *b, w[0], w[1], 5.0, Color32::BLACK, &mut rng);
            }
        }
        let img = egui::ColorImage::new([T, T * n], c.flatten());
        self.brush_tex = Some(ctx.load_texture("pinceles", img, egui::TextureOptions::LINEAR));
    }

    /// Las siete muestras de contorno, con el mismo motor que dibuja en el
    /// lienzo. `Sin contorno` queda en blanco: la diagonal roja la pinta la fila.
    fn build_stroke_previews(&mut self, ctx: &egui::Context) {
        let col = self.doc.color1;
        if self.stroke_tex.is_some() && self.stroke_tex_color == col {
            return;
        }
        const W: usize = 40;
        const H: usize = 26;
        let n = doc::ALL_STROKES.len();
        let mut c = canvas::Canvas::new(W, H * n);
        let mut rng = shapes::Rng::new();

        for (i, st) in doc::ALL_STROKES.iter().enumerate() {
            let y = (i * H) as f32;
            match st.brush() {
                Some(b) => {
                    let pts = [
                        (6.0, y + 19.0),
                        (16.0, y + 8.0),
                        (26.0, y + 18.0),
                        (34.0, y + 7.0),
                    ];
                    for w in pts.windows(2) {
                        shapes::brush_stroke(&mut c, b, w[0], w[1], 6.0, col, &mut rng);
                    }
                }
                // Color sólido: un cuadrado lleno, como en el original.
                None if *st == doc::Stroke::Solid => {
                    for yy in (y as i32 + 5)..(y as i32 + 21) {
                        for xx in 12..28 {
                            c.set(xx, yy, col);
                        }
                    }
                }
                None => {}
            }
        }
        let img = egui::ColorImage::new([W, H * n], c.flatten());
        self.stroke_tex = Some(ctx.load_texture("contornos", img, egui::TextureOptions::LINEAR));
        self.stroke_tex_color = col;
    }

    /// El campo de matiz (eje X) por saturación (eje Y) del editor de color.
    /// Se genera una sola vez: no depende de nada que cambie.
    fn build_hs_texture(&mut self, ctx: &egui::Context) {
        if self.hs_tex.is_some() {
            return;
        }
        const W: usize = 238;
        const H: usize = 216;
        let mut px = Vec::with_capacity(W * H);
        for y in 0..H {
            let sat = 1.0 - y as f32 / (H - 1) as f32;
            for x in 0..W {
                let hue = x as f32 / (W - 1) as f32;
                let c = ecolor::Hsva::new(hue, sat, 1.0, 1.0).to_srgb();
                px.push(Color32::from_rgb(c[0], c[1], c[2]));
            }
        }
        let img = egui::ColorImage::new([W, H], px);
        self.hs_tex = Some(ctx.load_texture("campo_color", img, egui::TextureOptions::LINEAR));
    }

    // ------------------------------------------------------------- comandos

    fn has_unsaved_changes(&self) -> bool {
        self.doc.canvas.dirty_file || self.text_box.as_ref().is_some_and(|t| !t.s.is_empty())
    }

    fn reset_document_ui(&mut self) {
        self.text_box = None;
        self.flat_ok = false;
        self.t_grab = None;
        self.resizing = None;
        self.drawing = false;
        self.sel_tex = None;
        self.sel_dirty = false;
        self.tex = None;
        self.dialogs.close_all();
    }

    fn request_action(&mut self, action: PendingAction, ctx: &egui::Context) {
        if self.has_unsaved_changes() {
            self.dialogs.close_all();
            self.pending_action = Some(action);
        } else {
            self.perform_action(action, ctx);
        }
    }

    fn perform_action(&mut self, action: PendingAction, ctx: &egui::Context) {
        match action {
            PendingAction::New(w, h) => {
                // `load` y no `Doc::new`: los colores y la herramienta se conservan.
                self.doc.load(w, h, vec![Color32::WHITE; w * h]);
                self.path = None;
                self.reset_document_ui();
            }
            PendingAction::Open(path) => self.open_path(&path, ctx),
            PendingAction::Exit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn save_current(&mut self, ctx: &egui::Context) -> bool {
        // Guardar encima de una foto perdería las capas sin avisar: la primera
        // vez se pregunta dónde.
        let flattens = |p: &Path| self.doc.canvas.layers().len() > 1 && !is_project_name(p);
        match self.path.clone() {
            Some(path) if self.flat_ok || !flattens(&path) => {
                if self.text_box.is_some() {
                    self.commit_text(ctx);
                }
                self.save_to(&path)
            }
            _ => self.save_as(ctx),
        }
    }

    fn apply(&mut self, cmd: Cmd, ctx: &egui::Context) {
        match cmd {
            Cmd::New => self.request_action(PendingAction::New(DEFAULT_W, DEFAULT_H), ctx),
            Cmd::NewSized(w, h) => self.request_action(PendingAction::New(w, h), ctx),
            Cmd::OpenRecent(i) => {
                if let Some(p) = self.recent.get(i).cloned() {
                    self.request_action(PendingAction::Open(p), ctx);
                }
            }
            Cmd::Export(scale) => {
                self.commit_text(ctx);
                self.export(scale);
            }
            Cmd::CopyImage => {
                self.commit_text(ctx);
                self.doc.settle();
                let (w, h) = (self.doc.canvas.w, self.doc.canvas.h);
                self.doc.clipboard = Some((w, h, self.doc.canvas.flatten()));
                self.doc.clipboard_at = (0, 0);
                self.copy_to_system();
            }
            Cmd::Reveal => self.reveal(),
            Cmd::Open => self.open_file(ctx),
            Cmd::Save => {
                self.save_current(ctx);
            }
            Cmd::SaveAs => {
                self.save_as(ctx);
            }
            Cmd::Undo => {
                self.doc.undo();
                self.sel_dirty = true;
            }
            Cmd::Redo => self.doc.redo(),
            Cmd::Cut | Cmd::Copy => {
                if self.doc.sel.is_none() {
                    self.status = lang::t("No hay nada seleccionado").into();
                } else {
                    if cmd == Cmd::Cut {
                        self.doc.cut_selection();
                    } else {
                        self.doc.copy_selection();
                    }
                    self.copy_to_system();
                }
            }
            Cmd::Paste => self.paste_from_system(ctx),
            Cmd::PasteFrom => self.paste_from_file(ctx),
            Cmd::SelectAll => self.doc.select_all(),
            Cmd::Delete => self.doc.delete_selection(),
            Cmd::Crop => self.doc.crop_to_selection(),
            Cmd::ResizeDialog => {
                self.dialogs.resize = true;
                self.dialogs.rw = 100.0;
                self.dialogs.rh = 100.0;
                self.dialogs.skew_x = 0.0;
                self.dialogs.skew_y = 0.0;
            }
            Cmd::PropertiesDialog => {
                self.dialogs.properties = true;
                self.dialogs.pw = self.doc.canvas.w as f32;
                self.dialogs.ph = self.doc.canvas.h as f32;
            }
            Cmd::Rotate(q) => {
                self.doc.settle();
                self.doc.canvas.rotate(q);
            }
            Cmd::FlipH => {
                self.doc.flip_horizontal();
                self.sel_dirty = true;
            }
            Cmd::FlipV => {
                self.doc.flip_vertical();
                self.sel_dirty = true;
            }
            Cmd::InvertColors => self.doc.invert_selection_colors(),
            Cmd::ZoomIn => self.adjust_zoom(1.0),
            Cmd::ZoomOut => self.adjust_zoom(-1.0),
            Cmd::Zoom100 => self.zoom = 1.0,
            Cmd::ZoomTo(i) => self.zoom = ZOOMS[i.min(ZOOMS.len() - 1)],
            Cmd::SetTheme(i) => {
                if i < self.themes.len() {
                    self.theme_idx = i;
                    self.install_style(ctx);
                }
            }
            Cmd::ToggleGrid => self.show_grid = !self.show_grid,
            Cmd::ToggleRulers => self.show_rulers = !self.show_rulers,
            Cmd::ToggleStatusBar => self.show_status = !self.show_status,
            Cmd::ToggleLayers => self.show_layers = !self.show_layers,
            Cmd::ToggleThumbnail => self.show_thumbnail = !self.show_thumbnail,
            Cmd::ToggleQatBelow => self.qat_below = !self.qat_below,
            Cmd::ToggleRibbonMin => self.ribbon_min = !self.ribbon_min,
            Cmd::Print => {
                if self.text_box.is_some() {
                    self.commit_text(ctx);
                }
                self.doc.settle();
                self.print_canvas(false);
            }
            Cmd::PrintPreview => {
                if self.text_box.is_some() {
                    self.commit_text(ctx);
                }
                self.doc.settle();
                self.print_canvas(true);
            }
            Cmd::FullScreen => {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            Cmd::ToggleCanvasOnly => self.canvas_only = !self.canvas_only,
            Cmd::About => self.dialogs.about = true,
            Cmd::Exit => self.request_action(PendingAction::Exit, ctx),
        }
    }

    // -------------------------------------------------------------- archivo

    /// Avisa de un fallo con un archivo. Un diálogo y no sólo la barra de estado,
    /// que puede estar oculta: creer que algo se guardó cuesta el dibujo.
    fn fail(&mut self, what: &'static str, error: String) {
        self.status = format!("{}: {error}", lang::t(what));
        if !cfg!(test) {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Lienzo")
                .set_description(&self.status)
                .show();
        }
    }

    /// Si un lienzo de ese tamaño se puede usar. Cuando no, lo avisa.
    fn check_size(&mut self, w: usize, h: usize, ctx: &egui::Context) -> bool {
        let ok = canvas::fits(w, h, max_side(ctx))
            && canvas::layers_fit(w, h, self.doc.canvas.layers().len());
        if !ok {
            self.status = too_big(w, h);
        }
        ok
    }

    /// Recuerda un archivo en la lista de recientes: el más nuevo primero, sin
    /// repetidos y con tope de ocho.
    fn remember(&mut self, path: &std::path::Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(8);
    }

    fn open_file(&mut self, ctx: &egui::Context) {
        let Some(path) = open_dialog().pick_file() else {
            return;
        };
        self.request_action(PendingAction::Open(path), ctx);
    }

    fn open_path(&mut self, path: &std::path::Path, ctx: &egui::Context) {
        let opened = if project::is_project(path) {
            self.load_project(path, ctx).map(|_| ())
        } else {
            read_image(path, max_side(ctx)).map(|(w, h, px)| self.doc.load(w, h, px))
        };
        match opened {
            Ok(()) => {
                self.reset_document_ui();
                self.path = Some(path.to_path_buf());
                self.remember(path);
                self.status = lang::t("Abierto").into();
            }
            Err(e) => self.fail("No pude abrir", e),
        }
    }

    /// Trae las capas de un `.lienzo` y devuelve qué archivo se editaba.
    fn load_project(
        &mut self,
        path: &Path,
        ctx: &egui::Context,
    ) -> Result<Option<std::path::PathBuf>, String> {
        let p = project::Project::read(path, max_side(ctx))
            .ok_or_else(|| lang::t("El archivo está dañado o es demasiado grande").to_string())?;
        self.doc.load(1, 1, vec![Color32::WHITE]);
        self.doc.canvas.load_layers(p.w, p.h, p.layers, p.active);
        Ok(p.path)
    }

    fn project(&self, path: Option<std::path::PathBuf>) -> project::Project {
        project::Project {
            w: self.doc.canvas.w,
            h: self.doc.canvas.h,
            active: self.doc.canvas.active(),
            layers: self.doc.settled_layers(),
            path,
        }
    }

    /// Guarda una copia a otra escala. `Guardar como` sólo cambia el formato;
    /// esto saca el mismo dibujo al doble o a la mitad sin tocar el original.
    fn export(&mut self, scale: u32) {
        let (w, h) = (
            (self.doc.canvas.w * scale as usize / 100).max(1),
            (self.doc.canvas.h * scale as usize / 100).max(1),
        );
        // El archivo no pasa por la GPU: sólo importa que entre en memoria.
        if !canvas::fits(w, h, usize::MAX) {
            self.fail("No pude exportar", too_big(w, h));
            return;
        }
        let Some(path) = save_dialog(&format!("copia-{w}x{h}"), 0) else {
            return;
        };
        self.doc.settle();
        let (cw, chh) = (self.doc.canvas.w, self.doc.canvas.h);
        let src = self.canvas_image();
        let buf = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let (sx, sy) = (x as usize * cw / w, y as usize * chh / h);
            *src.get_pixel(sx as u32, sy as u32)
        });
        match write_image(&buf, &path) {
            Ok(()) => self.status = format!("{}: {w} × {h} px", lang::t("Exportado")),
            Err(e) => self.fail("No pude exportar", e),
        }
    }

    /// Abre la carpeta del archivo y lo deja seleccionado.
    fn reveal(&mut self) {
        let Some(path) = self.path.clone() else {
            self.status = lang::t("Guardá el dibujo primero").into();
            return;
        };
        let r = if cfg!(target_os = "macos") {
            std::process::Command::new("open")
                .arg("-R")
                .arg(&path)
                .spawn()
        } else if cfg!(target_os = "windows") {
            std::process::Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn()
        } else {
            let dir = path.parent().unwrap_or(&path).to_path_buf();
            std::process::Command::new("xdg-open").arg(dir).spawn()
        };
        if let Err(e) = r {
            self.status = format!("{}: {e}", lang::t("No pude abrir el explorador"));
        }
    }

    /// "Pegar desde" de Paint: trae una imagen de disco y la deja flotando
    /// encima del dibujo, sin reemplazarlo — que es lo que la distingue de Abrir.
    fn paste_from_file(&mut self, ctx: &egui::Context) {
        let Some(path) = open_dialog().pick_file() else {
            return;
        };
        match read_image(&path, max_side(ctx)) {
            Ok((w, h, px)) => self.paste(w, h, px, ctx),
            Err(e) => self.fail("No pude abrir", e),
        }
    }

    /// Pegar agranda el lienzo eje por eje, así que se mide el resultado.
    fn paste(&mut self, w: usize, h: usize, px: Vec<Color32>, ctx: &egui::Context) {
        let (cw, ch) = (self.doc.canvas.w, self.doc.canvas.h);
        if self.check_size(cw.max(w), ch.max(h), ctx) {
            // El portapapeles es del sistema: es nuestro si trae lo que copiamos.
            let own = matches!(&self.doc.clipboard, Some((ow, oh, o)) if (*ow, *oh) == (w, h) && *o == px);
            self.doc.paste(w, h, px);
            let max = (
                (self.doc.canvas.w - w) as i32,
                (self.doc.canvas.h - h) as i32,
            );
            let beside = own.then(|| self.beside_original(w, h, max)).flatten();
            let (x, y) = beside.unwrap_or_else(|| self.visible_corner());
            if let Some(sel) = &mut self.doc.sel {
                (sel.r.x, sel.r.y) = (x.min(max.0), y.min(max.1));
            }
            if own {
                // Pegar otra vez sigue la escalera en vez de tapar lo pegado.
                self.doc.clipboard_at = (x, y);
            }
            self.sel_dirty = true;
            self.status = lang::t("Pegado").into();
        }
    }

    /// Un poco corrido de donde se copió, para que se note y se pueda mover.
    /// `None` si ese lugar ya no está a la vista.
    fn beside_original(&self, w: usize, h: usize, max: (i32, i32)) -> Option<(i32, i32)> {
        let zoom = self.zoom();
        let step = (16.0 / zoom).ceil() as i32;
        let next = |v: i32, max: i32| {
            let to = if v + step <= max { v + step } else { v - step };
            to.clamp(0, max)
        };
        let at = self.doc.clipboard_at;
        let (x, y) = (next(at.0, max.0), next(at.1, max.1));
        let center = vec2(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
        self.canvas_view_rect
            .contains(self.canvas_rect.min + center * zoom)
            .then_some((x, y))
    }

    /// El píxel del lienzo que está en la esquina de arriba a la izquierda de
    /// lo que se ve. Si hay algo tapado, deja lugar para los tiradores.
    fn visible_corner(&self) -> (i32, i32) {
        let hidden = self.canvas_view_rect.min - self.canvas_rect.min;
        let at = |d: f32| {
            if d > 0.0 {
                ((d + GRAB * 5.0) / self.zoom()) as i32
            } else {
                0
            }
        };
        (at(hidden.x), at(hidden.y))
    }

    fn save_as(&mut self, ctx: &egui::Context) -> bool {
        let stem = self.path.as_ref().and_then(|p| p.file_stem());
        let stem = stem.map_or("dibujo".into(), |s| s.to_string_lossy().into_owned());
        let Some(path) = save_dialog(&stem, self.doc.canvas.layers().len()) else {
            return false;
        };
        if self.text_box.is_some() {
            self.commit_text(ctx);
        }
        if self.save_to(&path) {
            self.path = Some(path);
            self.flat_ok = true;
            true
        } else {
            false
        }
    }

    fn save_to(&mut self, path: &std::path::Path) -> bool {
        self.doc.settle();
        let project = is_project_name(path);
        let saved = if project {
            write_file(path, |tmp| self.project(None).write(tmp))
        } else {
            write_image(&self.canvas_image(), path)
        };
        match saved {
            Ok(()) => {
                self.doc.canvas.dirty_file = false;
                self.remember(path);
                self.status = format!("{}: {}", lang::t("Guardado"), path.display());
                if !project && self.doc.canvas.layers().len() > 1 {
                    self.status += " · ";
                    self.status += lang::t("Las capas sólo se conservan en un archivo .lienzo");
                }
                true
            }
            Err(e) => {
                self.fail("No pude guardar", e);
                false
            }
        }
    }

    fn canvas_image(&self) -> image::RgbaImage {
        let (w, h) = (self.doc.canvas.w as u32, self.doc.canvas.h as u32);
        image::RgbaImage::from_raw(w, h, project::to_rgba(&self.doc.canvas.flatten()))
            .expect("cuatro bytes por píxel")
    }

    fn print_canvas(&mut self, preview: bool) {
        let path = std::env::temp_dir().join(format!("lienzo-print-{}.png", std::process::id()));
        if let Err(e) = on_white(&self.canvas_image()).save(&path) {
            self.status = format!("{}: {e}", lang::t("No pude imprimir"));
            return;
        }

        if preview {
            self.status = match open_system_viewer(&path) {
                Ok(()) => lang::t("Vista previa abierta en el visor del sistema").into(),
                Err(e) => format!("{}: {e}", lang::t("No pude abrir la vista previa")),
            };
            return;
        }

        self.status = match send_to_system_printer(&path) {
            Ok(()) => lang::t("Enviado a la impresora predeterminada").into(),
            Err(print_error) => match open_system_viewer(&path) {
                Ok(()) => lang::t("Imprimí desde el visor que se abrió").into(),
                Err(_) => format!("{}: {print_error}", lang::t("No pude imprimir")),
            },
        };
    }

    // --------------------------------------------------------- portapapeles

    /// Copiar hacia afuera. egui tiene `OutputCommand::CopyImage`, pero acá
    /// vamos directo a arboard para que sea el mismo camino en las dos
    /// direcciones.
    fn copy_to_system(&mut self) {
        let Some((w, h, px)) = self.doc.clipboard.clone() else {
            return;
        };
        let mut bytes = Vec::with_capacity(w * h * 4);
        for p in &px {
            // Lo de afuera de un lazo sale transparente, y blanco para los
            // programas que ignoran el alfa.
            bytes.extend_from_slice(&match *p {
                Color32::TRANSPARENT => [255, 255, 255, 0],
                p => p.to_srgba_unmultiplied(),
            });
        }
        let img = arboard::ImageData {
            width: w,
            height: h,
            bytes: std::borrow::Cow::Owned(bytes),
        };
        match arboard::Clipboard::new().and_then(|mut c| c.set_image(img)) {
            Ok(()) => self.status = lang::t("Copiado").into(),
            Err(e) => self.status = format!("{}: {e}", lang::t("No pude copiar")),
        }
    }

    /// Pegar desde afuera. egui **no tiene** evento de pegar imagen —el issue
    /// #2108 lleva abierto desde 2022—, así que se llama a arboard directo.
    /// Lo pegado se convierte en una selección flotante, que es la misma
    /// maquinaria de la herramienta Seleccionar: pegar no es una función nueva.
    fn paste_from_system(&mut self, ctx: &egui::Context) {
        match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
            Ok(img) => {
                let (w, h) = (img.width, img.height);
                let px = project::from_rgba(&img.bytes);
                self.paste(w, h, px, ctx);
            }
            // Sin imagen en el portapapeles, se cae al portapapeles interno.
            Err(_) => {
                if let Some((w, h, px)) = self.doc.clipboard.clone() {
                    self.paste(w, h, px, ctx);
                }
            }
        }
    }

    // -------------------------------------------------------------- teclado

    fn keyboard(&mut self, ctx: &egui::Context) -> Vec<Cmd> {
        let mut cmds = Vec::new();
        let paste_keys_were_down = self.paste_keys_down;
        let (focused, refocused) = ctx.input(|i| {
            let gained = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
            (i.focused, i.events.iter().any(gained))
        });
        self.paste_keys_down = focused && system_paste_keys_down();
        let system_paste_pressed = is_system_paste_pressed(
            focused,
            refocused,
            self.paste_keys_down,
            paste_keys_were_down,
        );
        if self.found.is_some() {
            return cmds;
        }
        if self.pending_action.is_some() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.pending_action = None;
                self.allow_close = false;
            }
            return cmds;
        }
        // Mientras se escribe en un campo de la barra —zoom, paso o grosor—,
        // Backspace, Ctrl+A y el resto son suyos. El cuadro de texto del lienzo
        // sigue de largo: abajo tiene sus propias teclas.
        if self.text_box.is_none() && !self.dialogs.any_open() && ctx.text_edit_focused() {
            return cmds;
        }
        // Si hay un cuadro de texto o un diálogo abierto, las teclas son suyos.
        // Antes esto miraba `memory().focused()`, que devuelve `Some` en cuanto
        // *cualquier* widget toma el foco —un botón recién clickeado incluido—
        // y dejaba todos los atajos muertos.
        // Escape sale de lo que sea que esté encima: diálogo, menú o cuadro de
        // texto. Va antes que todo y corta acá, para que la misma tecla no
        // cierre además el polígono a medio hacer que hay debajo.
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.text_box.take().is_some() {
                self.t_grab = None;
                self.tab = Tab::Home;
                return cmds;
            }
            if self.dialogs.close_all() {
                return cmds;
            }
            if self.canvas_only {
                self.canvas_only = false;
                return cmds;
            }
        }
        // Ctrl+Enter confirma sin sacar la mano del teclado. `Enter` solo hace
        // un salto de línea, como en cualquier cuadro de varias líneas.
        if self.text_box.is_some()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
        {
            self.commit_text(ctx);
            return cmds;
        }
        if self.text_box.is_some() || self.dialogs.any_open() {
            return cmds;
        }
        // Ctrl + rueda en todos los sistemas; Cmd también sirve en macOS. Se
        // lee el evento crudo porque `zoom_delta` suaviza una muesca durante
        // varios frames y hacía saltar más de un nivel. El gesto de pellizcar
        // llega por `Event::Zoom` y comparte el mismo camino.
        let wheel_zoom = ctx.input(|i| {
            i.pointer
                .hover_pos()
                .filter(|p| self.canvas_view_rect.contains(*p))
                .map(|_| i.raw.events.iter().map(zoom_event_direction).sum::<f32>())
                .filter(|delta| delta.abs() > f32::EPSILON)
        });
        if let Some(direction) = wheel_zoom {
            cmds.push(if direction > 0.0 {
                Cmd::ZoomIn
            } else {
                Cmd::ZoomOut
            });
        }
        ctx.input(|i| {
            let m = i.modifiers;
            let cmd = m.command;
            use egui::Key as K;
            for (key, c) in [
                (K::N, Cmd::New),
                (K::O, Cmd::Open),
                (K::Z, Cmd::Undo),
                (K::Y, Cmd::Redo),
                (K::A, Cmd::SelectAll),
                (K::W, Cmd::ResizeDialog),
                (K::E, Cmd::PropertiesDialog),
            ] {
                if cmd && i.key_pressed(key) {
                    cmds.push(c);
                }
            }

            // Cortar, copiar y pegar **no llegan como tecla**: egui-winit los
            // intercepta antes y los convierte en eventos propios.
            for ev in &i.events {
                match ev {
                    egui::Event::Cut => cmds.push(Cmd::Cut),
                    egui::Event::Copy => cmds.push(Cmd::Copy),
                    _ => {}
                }
            }

            // `egui-winit` entrega Paste si pudo leer texto. Para imágenes,
            // Windows usa el estado nativo y los demás sistemas la liberación
            // de V. `paste_keys_were_down` evita pegar otra vez al soltarla.
            if i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
                || system_paste_pressed
                || (cmd && i.key_released(K::V) && !paste_keys_were_down)
            {
                cmds.push(Cmd::Paste);
            }
            if cmd && i.key_pressed(K::S) {
                cmds.push(if m.shift { Cmd::SaveAs } else { Cmd::Save });
            }
            if cmd && m.shift && i.key_pressed(K::I) {
                cmds.push(Cmd::InvertColors);
            }
            // El `+` llega como `Plus` o como `Equals` según el teclado y la
            // distribución; en el numérico, además, por otra tecla física.
            if cmd && (i.key_pressed(K::Plus) || i.key_pressed(K::Equals)) {
                cmds.push(Cmd::ZoomIn);
            }
            if cmd && i.key_pressed(K::Minus) {
                cmds.push(Cmd::ZoomOut);
            }
            if cmd && i.key_pressed(K::Num0) {
                cmds.push(Cmd::Zoom100);
            }
            if i.key_pressed(K::Delete) || i.key_pressed(K::Backspace) {
                cmds.push(Cmd::Delete);
            }
        });
        // Escape y Enter cierran una curva o un polígono a medio hacer.
        let close =
            ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter));
        if close {
            if self.doc.is_multistep_active() {
                self.doc.finish_multistep();
            } else {
                self.doc.commit_selection();
            }
        }
        cmds
    }

    // --------------------------------------------------------------- lienzo

    fn canvas_area(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme().clone();
        let zoom = self.zoom();
        let (cw, ch) = (self.doc.canvas.w, self.doc.canvas.h);
        self.canvas_view_rect = ui.max_rect();

        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, Color32::from(theme.workspace));

        // Con reglas hay que reservarles el lugar: antes se dibujaban 8 px por
        // encima del lienzo con sólo 6 px de margen, así que quedaban
        // recortadas y la casilla parecía no hacer nada.
        const RULER: f32 = 22.0;
        let pad = if self.show_rulers { RULER + 4.0 } else { 6.0 };

        egui::ScrollArea::both()
            .id_salt("lienzo")
            // Siempre visibles, aunque el lienzo entre entero: así se ve de un
            // vistazo si hay algo fuera de cuadro.
            .scroll_bar_visibility(
                egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
            )
            // Sin esto el área se encoge al tamaño del contenido, así que la
            // barra vertical quedaba flotando en el medio de la ventana con
            // gris a la derecha, en vez de pegada al borde como en Paint.
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(pad);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    let size = vec2(cw as f32 * zoom, ch as f32 * zoom);
                    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
                    self.canvas_rect = rect;

                    // SW: corchetes de puntería en las cuatro esquinas. Marcan
                    // el área sin encerrarla, que es la diferencia entre un visor
                    // y una ventana.
                    if theme.chrome == theme::Chrome::Holo {
                        let p = ui.painter();
                        let s = egui::Stroke::new(1.0, Color32::from(theme.accent_hot));
                        let l = 18.0;
                        let o = rect.expand(6.0);
                        for (esq, dx, dy) in [
                            (o.left_top(), 1.0, 1.0),
                            (o.right_top(), -1.0, 1.0),
                            (o.left_bottom(), 1.0, -1.0),
                            (o.right_bottom(), -1.0, -1.0),
                        ] {
                            p.line_segment([esq, esq + vec2(l * dx, 0.0)], s);
                            p.line_segment([esq, esq + vec2(0.0, l * dy)], s);
                        }
                    }

                    // 2077: los canales separados en los bordes, en vez de sombra.
                    // En un editor de píxeles la aberración cromática es una
                    // referencia que se entiende sola.
                    if theme.chrome == theme::Chrome::Neon {
                        let p = ui.painter();
                        for (dx, dy, c) in [
                            (-3.0, 0.0, theme.accent),
                            (3.0, 0.0, theme.accent_alt),
                            (0.0, 4.0, theme.accent_hot),
                        ] {
                            p.rect_stroke(
                                rect.translate(vec2(dx, dy)),
                                0.0,
                                egui::Stroke::new(2.0, Color32::from(c)),
                                egui::StrokeKind::Outside,
                            );
                        }
                    }

                    // En el chrome propio el lienzo flota: papel sobre una mesa,
                    // no un widget dentro de otro. Los clones no llevan sombra —
                    // Paint no la tiene y ahí la gracia es parecerse.
                    // Marco hundido de Windows clásico alrededor del lienzo.
                    if theme.chrome == theme::Chrome::Palette {
                        let sombra = egui::Stroke::new(1.0, Color32::from_rgb(0x80, 0x80, 0x80));
                        let luz = egui::Stroke::new(1.0, Color32::WHITE);
                        let o = rect.expand(2.0);
                        let p = ui.painter();
                        p.line_segment([o.left_bottom(), o.left_top()], sombra);
                        p.line_segment([o.left_top(), o.right_top()], sombra);
                        p.line_segment([o.right_top(), o.right_bottom()], luz);
                        p.line_segment([o.right_bottom(), o.left_bottom()], luz);
                    }
                    if theme.chrome == theme::Chrome::Studio {
                        for (d, a) in [(10.0, 22u8), (6.0, 26), (3.0, 30), (1.0, 46)] {
                            ui.painter().rect_filled(
                                rect.translate(vec2(0.0, d * 0.45)).expand(d),
                                0.0,
                                Color32::from_black_alpha(a),
                            );
                        }
                    }

                    // El bitmap.
                    self.paint_checker(ui, rect);
                    if let Some(t) = &self.tex {
                        ui.painter().image(
                            t.id(),
                            rect,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.painter().rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                        egui::StrokeKind::Outside,
                    );

                    // Reglas: dos franjas graduadas con números, como en Paint.
                    if self.show_rulers {
                        let p = ui.painter();
                        let bg = Color32::from(theme.surface_alt);
                        let line = Color32::from(theme.border_strong);
                        let txt = Color32::from(theme.text_dim);

                        let top = egui::Rect::from_min_max(
                            Pos2::new(rect.left() - RULER, rect.top() - RULER),
                            Pos2::new(rect.right(), rect.top()),
                        );
                        let left = egui::Rect::from_min_max(
                            Pos2::new(rect.left() - RULER, rect.top() - RULER),
                            Pos2::new(rect.left(), rect.bottom()),
                        );
                        for r in [top, left] {
                            p.rect_filled(r, 0.0, bg);
                            p.rect_stroke(
                                r,
                                0.0,
                                egui::Stroke::new(1.0, line),
                                egui::StrokeKind::Inside,
                            );
                        }

                        // Marca gruesa y número cada 100 px de lienzo; fina cada 10.
                        // Con poco zoom se ralea para que no quede un borrón.
                        let minor = if zoom >= 2.0 {
                            10
                        } else if zoom >= 0.5 {
                            50
                        } else {
                            200
                        };
                        let major = if zoom >= 0.5 { 100 } else { 500 };
                        let f = egui::FontId::proportional(9.0);

                        for x in (0..=cw).step_by(minor) {
                            let sx = rect.left() + x as f32 * zoom;
                            if sx > rect.right() {
                                break;
                            }
                            let big = x % major == 0;
                            let h = if big { 9.0 } else { 4.0 };
                            p.line_segment(
                                [
                                    Pos2::new(sx, rect.top() - h),
                                    Pos2::new(sx, rect.top() - 1.0),
                                ],
                                egui::Stroke::new(1.0, line),
                            );
                            if big && x > 0 {
                                p.text(
                                    Pos2::new(sx + 2.0, rect.top() - RULER + 2.0),
                                    egui::Align2::LEFT_TOP,
                                    x.to_string(),
                                    f.clone(),
                                    txt,
                                );
                            }
                        }
                        for y in (0..=ch).step_by(minor) {
                            let sy = rect.top() + y as f32 * zoom;
                            if sy > rect.bottom() {
                                break;
                            }
                            let big = y % major == 0;
                            let w = if big { 9.0 } else { 4.0 };
                            p.line_segment(
                                [
                                    Pos2::new(rect.left() - w, sy),
                                    Pos2::new(rect.left() - 1.0, sy),
                                ],
                                egui::Stroke::new(1.0, line),
                            );
                            if big && y > 0 {
                                p.text(
                                    Pos2::new(rect.left() - RULER + 2.0, sy + 1.0),
                                    egui::Align2::LEFT_TOP,
                                    y.to_string(),
                                    f.clone(),
                                    txt,
                                );
                            }
                        }

                        // Dónde está el cursor, como el original.
                        if let Some(m) = resp.hover_pos() {
                            let s = egui::Stroke::new(1.0, Color32::from(theme.accent));
                            p.line_segment(
                                [
                                    Pos2::new(m.x, rect.top() - RULER),
                                    Pos2::new(m.x, rect.top()),
                                ],
                                s,
                            );
                            p.line_segment(
                                [
                                    Pos2::new(rect.left() - RULER, m.y),
                                    Pos2::new(rect.left(), m.y),
                                ],
                                s,
                            );
                        }
                    }

                    // Cuadrícula. Antes tenía una compuerta a 400% de zoom, así que
                    // a tamaño normal la casilla no hacía nada visible.
                    if self.show_grid && zoom >= 1.0 {
                        let g = Color32::from_rgba_unmultiplied(0, 0, 0, 36);
                        let s = egui::Stroke::new(1.0, g);
                        // Con celdas de menos de 4 px la grilla es un borrón gris:
                        // se salta de a diez, como hace Paint.
                        let step = if zoom >= 4.0 { 1 } else { 10 };
                        for x in (0..=cw).step_by(step) {
                            let px = rect.left() + x as f32 * zoom;
                            ui.painter().line_segment(
                                [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
                                s,
                            );
                        }
                        for y in (0..=ch).step_by(step) {
                            let py = rect.top() + y as f32 * zoom;
                            ui.painter().line_segment(
                                [Pos2::new(rect.left(), py), Pos2::new(rect.right(), py)],
                                s,
                            );
                        }
                    }

                    self.handle_pointer(ui, &resp, rect, zoom);
                    self.set_cursor(ui, &resp, rect, zoom);
                    self.draw_overlays(ui, rect, zoom);
                    self.resize_handles(ui, rect, zoom, &theme);
                });
                ui.add_space(6.0);
            });
    }

    /// El cursor cambia con la herramienta, como en Paint.
    ///
    /// Con dos criterios distintos a propósito:
    ///
    /// - Las herramientas que **cargan un tamaño** —lápiz, pincel y goma— se
    ///   dibujan solas: se esconde el cursor del sistema y se pinta el contorno
    ///   del grosor real. Paint usa un dibujito fijo y no te deja ver cuán
    ///   grande es la goma hasta que borrás algo; esto es mejor y sale gratis.
    /// - El resto usa un cursor del sistema. egui sólo puede pedir los treinta
    ///   y pico que trae el sistema operativo —no acepta mapas de bits—, y para
    ///   una cruz o una lupa el del sistema es el correcto igual.
    fn set_cursor(&self, ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect, zoom: f32) {
        use egui::CursorIcon as C;
        if !resp.hovered() {
            return;
        }
        let ctx = ui.ctx();

        // Sobre una selección el cursor dice qué va a pasar al arrastrar:
        // estirar por la manija, o mover desde adentro.
        if self.doc.tool == Tool::Select {
            if let (Some(sel), Some(m)) = (&self.doc.sel, ui.input(|i| i.pointer.hover_pos())) {
                let c = ((m.x - rect.left()) / zoom, (m.y - rect.top()) / zoom);
                let grab = GRAB / zoom;
                if let Some(h) = self.doc.rotate_handle(grab) {
                    if self.doc.turning().is_some() {
                        ctx.set_cursor_icon(C::Grabbing);
                        return;
                    }
                    if (c.0 - h.0).hypot(c.1 - h.1) <= grab {
                        ctx.set_cursor_icon(C::Grab);
                        return;
                    }
                }
                // Las manijas van en ronda: cada 45° de giro, la siguiente.
                let turned = (sel.angle.to_degrees() / 45.0).round() as usize;
                for i in 0..8 {
                    let h = sel.handle(i);
                    if (c.0 - h.0).abs() <= grab && (c.1 - h.1).abs() <= grab {
                        ctx.set_cursor_icon(match (i + turned) % 8 {
                            0 | 4 => C::ResizeNwSe,
                            2 | 6 => C::ResizeNeSw,
                            1 | 5 => C::ResizeVertical,
                            _ => C::ResizeHorizontal,
                        });
                        return;
                    }
                }
                if sel.contains(c) {
                    ctx.set_cursor_icon(C::Move);
                    return;
                }
            }
        }

        match self.doc.tool {
            Tool::Pencil | Tool::Brush | Tool::Eraser => {
                ctx.set_cursor_icon(C::None);
                if let Some(m) = ui.input(|i| i.pointer.hover_pos()) {
                    let w = (self.doc.width * zoom).max(6.0);
                    // Dos trazos, claro sobre oscuro: un contorno de un solo
                    // color desaparece sobre el dibujo justo cuando más falta.
                    let fuera = egui::Stroke::new(3.0, Color32::from_black_alpha(120));
                    let dentro = egui::Stroke::new(1.0, Color32::WHITE);
                    if self.doc.tool == Tool::Eraser {
                        // La goma de Paint es cuadrada, y se nota al borrar.
                        let q = egui::Rect::from_center_size(m, vec2(w, w));
                        for s in [fuera, dentro] {
                            ui.painter()
                                .rect_stroke(q, 0.0, s, egui::StrokeKind::Middle);
                        }
                    } else {
                        for s in [fuera, dentro] {
                            ui.painter().circle_stroke(m, w / 2.0, s);
                        }
                    }
                }
            }
            Tool::Text => ctx.set_cursor_icon(C::Text),
            Tool::Magnifier => ctx.set_cursor_icon(C::ZoomIn),
            // El cuentagotas se dibuja: lo que importa es **qué píxel** vas a
            // tomar, y una cruz del sistema no dice cuál ni qué color tiene.
            // La punta cae exacta sobre el píxel y al lado va la muestra de lo
            // que hay debajo — eso Paint no lo hace y acá sale gratis.
            Tool::Picker => {
                ctx.set_cursor_icon(C::None);
                if let Some(m) = ui.input(|i| i.pointer.hover_pos()) {
                    let p = ui.painter();
                    let fuera = egui::Stroke::new(3.0, Color32::from_black_alpha(140));
                    let dentro = egui::Stroke::new(1.4, Color32::WHITE);
                    // El cuerpo, en diagonal, con la punta en el puntero.
                    let cuerpo = [m + vec2(3.0, -3.0), m + vec2(13.0, -13.0)];
                    let bulbo = [m + vec2(11.0, -15.0), m + vec2(17.0, -9.0)];
                    for st in [fuera, dentro] {
                        p.line_segment(cuerpo, st);
                        p.line_segment(bulbo, st);
                        p.line_segment([m, m + vec2(4.0, -4.0)], st);
                    }
                    // La muestra de lo que hay debajo.
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        let cx = ((pos.x - rect.left()) / zoom) as i32;
                        let cy = ((pos.y - rect.top()) / zoom) as i32;
                        if let Some(c) = self.doc.canvas.geti(cx, cy) {
                            let sw =
                                egui::Rect::from_min_size(m + vec2(8.0, 4.0), vec2(16.0, 16.0));
                            p.rect_filled(sw, 0.0, c);
                            p.rect_stroke(
                                sw,
                                0.0,
                                egui::Stroke::new(1.0, Color32::WHITE),
                                egui::StrokeKind::Outside,
                            );
                            p.rect_stroke(
                                sw.expand(1.0),
                                0.0,
                                egui::Stroke::new(1.0, Color32::from_black_alpha(140)),
                                egui::StrokeKind::Outside,
                            );
                        }
                    }
                }
            }
            Tool::Fill => ctx.set_cursor_icon(C::Cell),
            Tool::Shape | Tool::Select => ctx.set_cursor_icon(C::Crosshair),
        }
    }

    /// Se maneja con el estado crudo del puntero, no con `Response::clicked` ni
    /// `dragged`. Con `Sense::click_and_drag` egui **posterga** la decisión de
    /// si fue clic o arrastre hasta que el cursor se mueve unos 6 px, así que
    /// `drag_started` llega tarde y todo trazo perdía su comienzo. Para una
    /// superficie de dibujo eso es inaceptable: acá el trazo empieza donde
    /// bajaste el botón.
    fn handle_pointer(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        rect: egui::Rect,
        zoom: f32,
    ) {
        let to_canvas = |p: Pos2| ((p.x - rect.left()) / zoom, (p.y - rect.top()) / zoom);

        let (l_down, r_down, released, pos, shift, held) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.secondary_pressed(),
                i.pointer.any_released(),
                i.pointer.interact_pos(),
                i.modifiers.shift,
                i.pointer.primary_down(),
            )
        });
        let Some(pos) = pos else { return };
        let c = to_canvas(pos);

        if resp.hovered() {
            self.position = format!("{}, {} px", c.0 as i32, c.1 as i32);
        }

        // La lupa hace zoom acá, no en el documento: es cosa de la vista.
        if self.doc.tool == Tool::Magnifier {
            if resp.hovered() && l_down {
                self.adjust_zoom(1.0);
            } else if resp.hovered() && r_down {
                self.adjust_zoom(-1.0);
            }
            return;
        }

        let presses = (l_down || r_down) && resp.hovered();
        if presses && self.doc.tool != Tool::Picker && !self.doc.canvas.active_layer().visible {
            self.status = lang::t("La capa está oculta").into();
            return;
        }

        // El texto no pinta: abre un cuadro sobre el lienzo y se edita ahí.
        if self.doc.tool == Tool::Text {
            self.text_pointer(resp, c, l_down, held, released, zoom);
            return;
        }

        if presses {
            self.drawing = true;
            // Las manijas miden lo mismo en pantalla a cualquier zoom, así
            // que el radio de agarre se mide en píxeles del lienzo.
            self.doc.down(c, r_down, GRAB / zoom);
            self.sel_dirty = true;
        } else if self.drawing {
            if released {
                self.doc.up(c);
                self.drawing = false;
                self.sel_dirty = true;
            } else {
                self.doc.drag_to(c, shift);
                if let Some(deg) = self.doc.turning() {
                    self.position = format!("{deg:.0}°");
                }
                if self.doc.sel.is_some() {
                    self.sel_dirty = true;
                }
            }
        }
    }

    /// Los tres tiradores blancos de Paint: derecha, abajo y esquina. Arrastran
    /// el **lienzo**, no la imagen: lo que aparece se rellena con el Color 2.
    /// Crear, mover y estirar el cuadro de texto.
    ///
    /// Un clic afuera **confirma** el cuadro anterior y empieza uno nuevo, que
    /// es lo que hace Paint: no hay botón de aceptar, salir es aceptar.
    fn text_pointer(
        &mut self,
        resp: &egui::Response,
        c: (f32, f32),
        l_down: bool,
        held: bool,
        released: bool,
        zoom: f32,
    ) {
        if released {
            // Un clic sin arrastre deja una caja de cero: se le da un tamaño
            // usable en vez de una raya invisible.
            if self.t_grab == Some(TGrab::New) {
                if let Some(tb) = self.text_box.as_mut() {
                    if tb.w < text::MIN_W || tb.h < text::MIN_H {
                        let (x, y) = (tb.x, tb.y);
                        *tb = TextBox::default_at(x, y);
                    }
                }
            }
            self.t_grab = None;
            return;
        }

        if l_down && resp.hovered() {
            // Las manijas miden lo mismo en pantalla a cualquier zoom, así que
            // el radio de agarre se mide en píxeles del lienzo.
            let grab = 7.0 / zoom;
            let start_new = match self.text_box.as_ref() {
                Some(tb) => {
                    let hit = T_HANDLES.iter().position(|(hx, hy)| {
                        let px = tb.x + hx * tb.w;
                        let py = tb.y + hy * tb.h;
                        (c.0 - px).abs() <= grab && (c.1 - py).abs() <= grab
                    });
                    let inside =
                        c.0 >= tb.x && c.0 <= tb.x + tb.w && c.1 >= tb.y && c.1 <= tb.y + tb.h;
                    match hit {
                        Some(i) => {
                            self.t_grab = Some(TGrab::Handle(i));
                            false
                        }
                        // Sobre el borde: se mueve entero. Adentro: el clic es
                        // del cuadro de edición, para poner el cursor.
                        None if inside => {
                            let borde = (c.0 - tb.x).abs() <= grab
                                || (c.0 - tb.x - tb.w).abs() <= grab
                                || (c.1 - tb.y).abs() <= grab
                                || (c.1 - tb.y - tb.h).abs() <= grab;
                            if borde {
                                self.t_grab = Some(TGrab::Move);
                            }
                            false
                        }
                        None => true,
                    }
                }
                None => true,
            };

            if start_new {
                let ctx = resp.ctx.clone();
                self.commit_text(&ctx);
                self.text_box = Some(TextBox::new(c.0, c.1, 0.0, 0.0));
                self.tab = Tab::Text;
                self.t_grab = Some(TGrab::New);
            }
            self.t_from = c;
            if let Some(tb) = self.text_box.as_ref() {
                self.t_orig = (tb.x, tb.y, tb.w, tb.h);
            }
        }

        if !held {
            return;
        }
        let Some(g) = self.t_grab else { return };
        let o = self.t_orig;
        let from = self.t_from;
        // Los tres se leen antes de pedir el préstamo mutable: `self` no puede
        // estar prestado de las dos formas en la misma expresión.
        let Some(tb) = self.text_box.as_mut() else {
            return;
        };
        match g {
            TGrab::New => {
                tb.x = from.0.min(c.0);
                tb.y = from.1.min(c.1);
                tb.w = (c.0 - from.0).abs();
                tb.h = (c.1 - from.1).abs();
            }
            TGrab::Move => {
                tb.x = o.0 + (c.0 - from.0);
                tb.y = o.1 + (c.1 - from.1);
            }
            TGrab::Handle(i) => {
                let (hx, hy) = T_HANDLES[i];
                let (mut l, mut t, mut r, mut b) = (o.0, o.1, o.0 + o.2, o.1 + o.3);
                // El eje con 0.5 no se toca; los otros se topan contra el
                // mínimo para que la caja no se dé vuelta al pasarse de largo.
                if hx == 0.0 {
                    l = c.0.min(r - text::MIN_W);
                } else if hx == 1.0 {
                    r = c.0.max(l + text::MIN_W);
                }
                if hy == 0.0 {
                    t = c.1.min(b - text::MIN_H);
                } else if hy == 1.0 {
                    b = c.1.max(t + text::MIN_H);
                }
                tb.x = l;
                tb.y = t;
                tb.w = r - l;
                tb.h = b - t;
            }
        }
    }

    /// Vuelca el cuadro al lienzo y lo cierra. Sin cuadro, o vacío, no hace
    /// nada: confirmar algo que no escribiste no debería ensuciar el historial.
    fn commit_text(&mut self, ctx: &egui::Context) {
        let Some(tb) = self.text_box.take() else {
            return;
        };
        self.t_grab = None;
        self.tab = Tab::Home;
        if !tb.s.is_empty() {
            self.doc.commit_selection();
            text::rasterize(
                ctx,
                &mut self.doc.canvas,
                &tb,
                self.doc.color1,
                self.doc.color2,
            );
        }
    }

    fn resize_handles(&mut self, ui: &mut egui::Ui, rect: egui::Rect, zoom: f32, theme: &Theme) {
        let (cw, ch) = (self.doc.canvas.w, self.doc.canvas.h);
        let spots = [
            (Pos2::new(rect.right(), rect.center().y), true, false),
            (Pos2::new(rect.center().x, rect.bottom()), false, true),
            (Pos2::new(rect.right(), rect.bottom()), true, true),
        ];
        for (i, (p, hx, hy)) in spots.iter().enumerate() {
            let hr = egui::Rect::from_center_size(*p, vec2(10.0, 10.0));
            // El cursor tiene que anticipar el eje que se modificará: con el
            // tirador de la esquina se redimensionan ambos, como en Paint.
            let cursor = canvas_resize_cursor(*hx, *hy);
            let resp = ui
                .interact(hr, ui.id().with(("tirador", i)), Sense::drag())
                .on_hover_cursor(cursor);
            ui.painter()
                .rect_filled(hr.shrink(2.0), 0.0, Color32::WHITE);
            ui.painter().rect_stroke(
                hr.shrink(2.0),
                0.0,
                egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                egui::StrokeKind::Inside,
            );

            if resp.dragged() {
                if let Some(m) = resp.interact_pointer_pos() {
                    let nw = if *hx {
                        (((m.x - rect.left()) / zoom).round() as i64).max(1) as usize
                    } else {
                        cw
                    };
                    let nh = if *hy {
                        (((m.y - rect.top()) / zoom).round() as i64).max(1) as usize
                    } else {
                        ch
                    };
                    let max = max_side(ui.ctx()).min(8000);
                    // El eje que no se arrastra conserva su tamaño, aunque sea mayor.
                    self.resizing = Some((nw.min(max.max(cw)), nh.min(max.max(ch))));
                }
            }
            if resp.drag_stopped() {
                if let Some((nw, nh)) = self.resizing.take() {
                    let bg = self.doc.color2;
                    if self.check_size(nw, nh, ui.ctx()) {
                        self.doc.settle();
                        self.doc.canvas.resize_canvas(nw, nh, bg);
                    }
                }
            }
        }

        // Contorno de lo que va a quedar, mientras se arrastra.
        if let Some((nw, nh)) = self.resizing {
            let pv = egui::Rect::from_min_size(rect.min, vec2(nw as f32 * zoom, nh as f32 * zoom));
            ui.painter().rect_stroke(
                pv,
                0.0,
                egui::Stroke::new(1.0, Color32::from(theme.accent)),
                egui::StrokeKind::Outside,
            );
            self.position = format!("{nw} × {nh} px");
        }
    }

    fn draw_overlays(&self, ui: &egui::Ui, rect: egui::Rect, zoom: f32) {
        let to_screen = |x: f32, y: f32| Pos2::new(rect.left() + x * zoom, rect.top() + y * zoom);
        let p = ui.painter();

        // Selección: los píxeles flotantes y el marco.
        if let Some(sel) = &self.doc.sel {
            let at = |h: shapes::Pt| {
                let c = sel.place(h);
                to_screen(c.0, c.1)
            };
            let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
            // Los colores son fijos y no del tema: el marco va sobre el dibujo,
            // y con un tema oscuro el texto es claro y no se vería en blanco.
            let (light, dark) = (Color32::WHITE, Color32::from_gray(70));
            if let Some(t) = &self.sel_tex {
                let mut mesh = egui::Mesh::with_texture(t.id());
                mesh.vertices = corners
                    .map(|h| egui::epaint::Vertex {
                        pos: at(h),
                        uv: h.into(),
                        color: Color32::WHITE,
                    })
                    .to_vec();
                mesh.indices = vec![0, 1, 2, 0, 2, 3];
                p.add(mesh);
            }
            if let Some(lasso) = sel.lasso.as_ref().filter(|p| p.len() > 1) {
                let (mut min_x, mut min_y, mut max_x, mut max_y) =
                    (lasso[0].0, lasso[0].1, lasso[0].0, lasso[0].1);
                for &(x, y) in &lasso[1..] {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
                let (w, h) = ((max_x - min_x).max(1.0), (max_y - min_y).max(1.0));
                let mut outline: Vec<Pos2> = lasso
                    .iter()
                    .map(|&(x, y)| at(((x - min_x) / w, (y - min_y) / h)))
                    .collect();
                outline.push(outline[0]);
                p.add(egui::Shape::line(
                    outline.clone(),
                    egui::Stroke::new(3.0, light),
                ));
                let offset = (ui.ctx().input(|i| i.time) as f32 * 16.0) % 8.0;
                p.extend(egui::Shape::dashed_line_with_offset(
                    &outline,
                    egui::Stroke::new(1.0, dark),
                    &[4.0],
                    &[4.0],
                    offset,
                ));
                ui.ctx().request_repaint();
            } else {
                // Doble marco para que se vea sobre cualquier fondo.
                for s in [egui::Stroke::new(3.0, light), egui::Stroke::new(1.0, dark)] {
                    p.add(egui::Shape::closed_line(corners.map(at).to_vec(), s));
                }
            }

            // El tirador redondo para girarla, unido al borde como en Word.
            if let Some(h) = self.doc.rotate_handle(GRAB / zoom) {
                let c = to_screen(h.0, h.1);
                for s in [egui::Stroke::new(3.0, light), egui::Stroke::new(1.0, dark)] {
                    p.line_segment([at((0.5, 0.0)), c], s);
                }
                p.circle(c, 6.0, light, egui::Stroke::new(1.5, dark));
                p.circle_filled(c, 2.0, dark);
            }

            // Las ocho manijas para estirarla. Miden lo mismo en pantalla a
            // cualquier zoom: son para el mouse, no parte del dibujo.
            for h in doc::SEL_HANDLES {
                let hr = egui::Rect::from_center_size(at(h), vec2(7.0, 7.0));
                p.rect_filled(hr, 0.0, light);
                p.rect_stroke(
                    hr,
                    0.0,
                    egui::Stroke::new(1.0, dark),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }

    // ------------------------------------------------------------- diálogos

    /// Los nueve desplegables anclados, todos juntos.
    ///
    /// Van en una función propia a propósito: cuando estaban sueltos entre los
    /// diálogos, un reemplazo del menú Archivo se los llevó por delante y la
    /// mitad de la cinta dejó de responder sin que nada fallara al compilar.
    fn anchored_menus(&mut self, ctx: &egui::Context, theme: &Theme, pending: &mut Vec<Cmd>) {
        let anchor = self.menu_anchor;

        if self.dialogs.paste_menu {
            let keep = ui::menu_panel(ctx, theme, "m_pegar", anchor, 176.0, |ui| {
                let mut stay = true;
                if ui::menu_row(ui, theme, Icon::I(Ico::Paste), lang::t("Pegar"), None) {
                    pending.push(Cmd::Paste);
                    stay = false;
                }
                if ui::menu_row(ui, theme, Icon::I(Ico::Open), lang::t("Pegar desde…"), None) {
                    pending.push(Cmd::PasteFrom);
                    stay = false;
                }
                stay
            });
            self.dialogs.paste_menu = keep;
        }

        if self.dialogs.select_menu {
            let mode = self.doc.select_mode;
            let transp = self.doc.transparent_selection;
            let mut set_mode = None;
            let mut flip_transp = false;
            let keep = ui::menu_panel(ctx, theme, "m_sel", anchor, 224.0, |ui| {
                use doc::SelectMode::*;
                let mut stay = true;
                for (label, m) in [
                    (lang::t("Selección rectangular"), Rectangular),
                    (lang::t("Selección de forma libre"), FreeForm),
                ] {
                    if ui::menu_row(ui, theme, Icon::None, label, Some(mode == m)) {
                        set_mode = Some(m);
                        stay = false;
                    }
                }
                ui::menu_sep(ui, theme);
                if ui::menu_row(ui, theme, Icon::None, lang::t("Seleccionar todo"), None) {
                    pending.push(Cmd::SelectAll);
                    stay = false;
                }
                if ui::menu_row(ui, theme, Icon::None, lang::t("Eliminar"), None) {
                    pending.push(Cmd::Delete);
                    stay = false;
                }
                ui::menu_sep(ui, theme);
                if ui::menu_row(
                    ui,
                    theme,
                    Icon::None,
                    lang::t("Selección transparente"),
                    Some(transp),
                ) {
                    flip_transp = true;
                }
                stay
            });
            if let Some(m) = set_mode {
                self.doc.select_mode = m;
            }
            if flip_transp {
                self.doc.transparent_selection = !transp;
            }
            self.dialogs.select_menu = keep;
        }

        if self.dialogs.brushes {
            self.build_brush_previews(ctx);
            let cur = self.doc.brush;
            let tex = self.brush_tex.clone();
            let mut pick = None;
            let keep = ui::menu_panel(ctx, theme, "m_pinceles", anchor, 4.0 * 42.0 + 8.0, |ui| {
                let mut stay = true;
                let n = shapes::ALL_BRUSHES.len() as f32;
                for (row, chunk) in shapes::ALL_BRUSHES.chunks(4).enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(1.0, 1.0);
                        for (col, b) in chunk.iter().enumerate() {
                            let i = row * 4 + col;
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                            if *b == cur {
                                ui.painter().rect_filled(
                                    r,
                                    2.0,
                                    Color32::from(theme.button_active),
                                );
                                ui.painter().rect_stroke(
                                    r,
                                    2.0,
                                    egui::Stroke::new(1.0, Color32::from(theme.accent)),
                                    egui::StrokeKind::Inside,
                                );
                            } else if resp.hovered() {
                                ui.painter()
                                    .rect_filled(r, 2.0, Color32::from(theme.button_hover));
                            }
                            if let Some(t) = &tex {
                                ui.painter().image(
                                    t.id(),
                                    r.shrink(3.0),
                                    egui::Rect::from_min_max(
                                        Pos2::new(0.0, i as f32 / n),
                                        Pos2::new(1.0, (i + 1) as f32 / n),
                                    ),
                                    Color32::WHITE,
                                );
                            }
                            if resp.on_hover_text(b.label()).clicked() {
                                pick = Some(*b);
                                stay = false;
                            }
                        }
                    });
                }
                stay
            });
            if let Some(b) = pick {
                self.doc.brush = b;
                self.doc.set_tool(Tool::Brush);
            }
            self.dialogs.brushes = keep;
        }

        for is_outline in [true, false] {
            let open = if is_outline {
                self.dialogs.outline_menu
            } else {
                self.dialogs.fill_menu
            };
            if !open {
                continue;
            }
            self.build_stroke_previews(ctx);
            let tex = self.stroke_tex.clone();
            let cur = if is_outline {
                self.doc.outline
            } else {
                self.doc.fill_style
            };
            let id = if is_outline {
                "m_contorno"
            } else {
                "m_relleno"
            };
            let mut pick = None;
            let keep = ui::menu_panel(ctx, theme, id, anchor, 182.0, |ui| {
                let mut stay = true;
                let n = doc::ALL_STROKES.len() as f32;
                for (i, st) in doc::ALL_STROKES.iter().enumerate() {
                    let uv = egui::Rect::from_min_max(
                        Pos2::new(0.0, i as f32 / n),
                        Pos2::new(1.0, (i + 1) as f32 / n),
                    );
                    let label = if is_outline {
                        st.outline_label()
                    } else {
                        st.fill_label()
                    };
                    if ui::menu_row_sample(
                        ui,
                        theme,
                        tex.as_ref().map(|t| (t.id(), uv)),
                        *st == doc::Stroke::None,
                        label,
                        *st == cur,
                    ) {
                        pick = Some(*st);
                        stay = false;
                    }
                }
                stay
            });
            if let Some(st) = pick {
                if is_outline {
                    self.doc.outline = st;
                } else {
                    self.doc.fill_style = st;
                }
            }
            if is_outline {
                self.dialogs.outline_menu = keep;
            } else {
                self.dialogs.fill_menu = keep;
            }
        }

        if self.dialogs.rotate_menu {
            let keep = ui::menu_panel(ctx, theme, "m_girar", anchor, 236.0, |ui| {
                let mut stay = true;
                for (label, icon, cmd) in [
                    (
                        lang::t("Girar 90° a la derecha"),
                        Icon::I(Ico::Rotate),
                        Cmd::Rotate(1),
                    ),
                    (
                        lang::t("Girar 90° a la izquierda"),
                        Icon::I(Ico::Rotate),
                        Cmd::Rotate(3),
                    ),
                    (lang::t("Girar 180°"), Icon::I(Ico::Rotate), Cmd::Rotate(2)),
                    (
                        lang::t("Voltear horizontalmente"),
                        Icon::I(Ico::FlipH),
                        Cmd::FlipH,
                    ),
                    (
                        lang::t("Voltear verticalmente"),
                        Icon::I(Ico::FlipV),
                        Cmd::FlipV,
                    ),
                ] {
                    if ui::menu_row(ui, theme, icon, label, None) {
                        pending.push(cmd);
                        stay = false;
                    }
                }
                ui::menu_sep(ui, theme);
                // No está en la cinta de Paint —vive en el menú contextual del
                // lienzo— pero acá queda alcanzable sin depender del atajo.
                if ui::menu_row(ui, theme, Icon::None, lang::t("Invertir color"), None) {
                    pending.push(Cmd::InvertColors);
                    stay = false;
                }
                stay
            });
            self.dialogs.rotate_menu = keep;
        }

        if self.dialogs.size_menu {
            let widths = if self.doc.tool == Tool::Eraser {
                [4.0f32, 6.0, 8.0, 10.0]
            } else {
                [1.0f32, 3.0, 5.0, 8.0]
            };
            let cur = self.doc.width;
            let limit = if self.doc.tool == Tool::Eraser {
                100.0
            } else {
                50.0
            };
            let mut custom = cur;
            let mut custom_changed = false;
            let mut pick = None;
            let keep = ui::menu_panel(ctx, theme, "m_tamano", anchor, 196.0, |ui| {
                let mut stay = true;
                for w in widths {
                    if ui::menu_row_width(ui, theme, w, (w - cur).abs() < 0.5) {
                        pick = Some(w);
                        stay = false;
                    }
                }
                ui::menu_sep(ui, theme);
                ui.label(lang::t("Grosor"));
                custom_changed = ui
                    .add(
                        egui::Slider::new(&mut custom, 1.0..=limit)
                            .step_by(1.0)
                            .suffix(" px")
                            .fixed_decimals(0),
                    )
                    .changed();
                stay
            });
            if let Some(w) = pick {
                self.doc.width = w;
            } else if custom_changed {
                self.doc.width = custom;
            }
            self.dialogs.size_menu = keep;
        }

        if self.dialogs.theme_menu {
            // Una fila por familia. Antes salían las dieciocho variantes y la
            // mitad de la lista era «… oscuro», que es justo lo que ya decide
            // el interruptor de Configuración.
            let names = theme::families(&self.themes, theme.dark);
            let cur = self.theme_idx;
            let mut pick = None;
            let keep = ui::menu_panel(ctx, theme, "m_tema", anchor, 194.0, |ui| {
                let mut stay = true;
                for (name, i) in &names {
                    if ui::menu_row(ui, theme, Icon::None, name, Some(*i == cur)) {
                        pick = Some(*i);
                        stay = false;
                    }
                }
                stay
            });
            if let Some(i) = pick {
                pending.push(Cmd::SetTheme(i));
            }
            self.dialogs.theme_menu = keep;
        }

        if self.dialogs.qat_menu {
            let flags = self.qat;
            let below = self.qat_below;
            let minimized = self.ribbon_min;
            let mut toggled = None;
            let keep = ui::menu_panel(ctx, theme, "m_qat", anchor, 272.0, |ui| {
                let mut stay = true;
                for (i, item) in ui::ALL_QAT.iter().enumerate() {
                    if ui::menu_row(ui, theme, Icon::None, item.label(), Some(flags[i])) {
                        toggled = Some(i);
                    }
                }
                ui::menu_sep(ui, theme);
                let mover = if below {
                    lang::t("Mostrar encima de la cinta")
                } else {
                    lang::t("Mostrar debajo de la cinta")
                };
                if ui::menu_row(ui, theme, Icon::None, mover, None) {
                    pending.push(Cmd::ToggleQatBelow);
                    stay = false;
                }
                let colapsar = if minimized {
                    lang::t("Expandir la cinta")
                } else {
                    lang::t("Minimizar la cinta")
                };
                if ui::menu_row(ui, theme, Icon::None, colapsar, None) {
                    pending.push(Cmd::ToggleRibbonMin);
                    stay = false;
                }
                stay
            });
            if let Some(i) = toggled {
                self.qat[i] = !self.qat[i];
            }
            self.dialogs.qat_menu = keep;
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) -> Vec<Cmd> {
        let mut pending: Vec<Cmd> = Vec::new();
        // Lo usan tanto los diálogos como los menús anclados.
        let theme = self.theme().clone();
        self.anchored_menus(ctx, &theme, &mut pending);
        let mut resize = self.dialogs.resize;
        if resize {
            const W: f32 = 340.0;
            const IW: f32 = W - 32.0;
            egui::Window::new("resize_dlg")
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .constrain(true)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .frame(ui::dialog_frame(&theme))
                .show(ctx, |ui| {
                    ui.set_width(W);
                    if ui::dialog_header(ui, &theme, W, lang::t("Cambiar tamaño y sesgar")) {
                        resize = false;
                    }

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;

                            caption(ui, &theme, lang::t("Cambiar tamaño"));
                            ui.horizontal(|ui| {
                                if ui::dlg_radio(
                                    ui,
                                    &theme,
                                    lang::t("Porcentaje"),
                                    self.dialogs.by_percent,
                                ) {
                                    self.dialogs.by_percent = true;
                                    self.dialogs.rw = 100.0;
                                    self.dialogs.rh = 100.0;
                                }
                                ui.add_space(10.0);
                                if ui::dlg_radio(
                                    ui,
                                    &theme,
                                    lang::t("Píxeles"),
                                    !self.dialogs.by_percent,
                                ) {
                                    // Al cambiar de unidad los campos pasan al
                                    // tamaño real: dejar «100» ahí querría decir
                                    // 100 píxeles, y eso encoge el dibujo sin
                                    // que nadie lo haya pedido.
                                    self.dialogs.by_percent = false;
                                    self.dialogs.rw = self.doc.canvas.w as f32;
                                    self.dialogs.rh = self.doc.canvas.h as f32;
                                }
                            });
                            ui.add_space(4.0);

                            let (tope, suf) = if self.dialogs.by_percent {
                                (1.0..=800.0, " %")
                            } else {
                                (1.0..=8000.0, " px")
                            };
                            // La proporción se guarda antes de tocar nada: en
                            // píxeles, atar el alto al ancho **con el mismo
                            // número** deformaría todo lo que no sea cuadrado.
                            let prop = self.doc.canvas.h as f32 / self.doc.canvas.w.max(1) as f32;

                            let mut rw = self.dialogs.rw;
                            let mut rh = self.dialogs.rh;
                            if ui::dlg_field(
                                ui,
                                &theme,
                                lang::t("Horizontal"),
                                &mut rw,
                                tope.clone(),
                                suf,
                            ) && self.dialogs.keep_ratio
                            {
                                rh = if self.dialogs.by_percent {
                                    rw
                                } else {
                                    (rw * prop).round()
                                };
                            }
                            if ui::dlg_field(ui, &theme, lang::t("Vertical"), &mut rh, tope, suf)
                                && self.dialogs.keep_ratio
                            {
                                rw = if self.dialogs.by_percent {
                                    rh
                                } else {
                                    (rh / prop).round()
                                };
                            }
                            self.dialogs.rw = rw;
                            self.dialogs.rh = rh;

                            ui.add_space(4.0);
                            if ui::dlg_check(
                                ui,
                                &theme,
                                lang::t("Mantener relación de aspecto"),
                                self.dialogs.keep_ratio,
                            ) {
                                self.dialogs.keep_ratio = !self.dialogs.keep_ratio;
                            }

                            ui::dlg_sep(ui, &theme, IW);

                            caption(ui, &theme, lang::t("Sesgar (grados)"));
                            ui.add_space(4.0);
                            let mut sx = self.dialogs.skew_x;
                            let mut sy = self.dialogs.skew_y;
                            ui::dlg_field(
                                ui,
                                &theme,
                                lang::t("Horizontal"),
                                &mut sx,
                                -89.0..=89.0,
                                "°",
                            );
                            ui::dlg_field(
                                ui,
                                &theme,
                                lang::t("Vertical"),
                                &mut sy,
                                -89.0..=89.0,
                                "°",
                            );
                            self.dialogs.skew_x = sx;
                            self.dialogs.skew_y = sy;
                            ui.add_space(12.0);
                        });
                    });

                    match ui::dialog_footer(
                        ui,
                        &theme,
                        W,
                        lang::t("Aceptar"),
                        Some(lang::t("Cancelar")),
                    ) {
                        Some(true) => {
                            let (w, h) = (self.doc.canvas.w as f32, self.doc.canvas.h as f32);
                            let (nw, nh) = if self.dialogs.by_percent {
                                (w * self.dialogs.rw / 100.0, h * self.dialogs.rh / 100.0)
                            } else {
                                (self.dialogs.rw, self.dialogs.rh)
                            };
                            let nw = nw.round().max(1.0) as usize;
                            let nh = nh.round().max(1.0) as usize;
                            let (sx, sy) = (self.dialogs.skew_x, self.dialogs.skew_y);
                            let (fw, fh) = canvas::skewed_size(nw, nh, sx, sy);
                            // Si no entra, el diálogo queda abierto para corregirlo.
                            if self.check_size(nw, nh, ctx) && self.check_size(fw, fh, ctx) {
                                let bg = self.doc.color2;
                                self.doc.settle();
                                self.doc.canvas.scale(nw, nh);
                                self.doc.canvas.skew(sx, sy, bg);
                                resize = false;
                            }
                        }
                        Some(false) => resize = false,
                        None => {}
                    }
                });
        }
        self.dialogs.resize = resize;

        let mut props = self.dialogs.properties;
        if props {
            const W: f32 = 372.0;
            let (mut w, mut h) = (self.dialogs.pw, self.dialogs.ph);
            let (cw, chh) = (self.doc.canvas.w, self.doc.canvas.h);
            let mut accept = false;

            egui::Window::new("props_dlg")
                // Sin esto egui los deja donde quedaron la última vez, y salían
                // fuera de la ventana.
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .constrain(true)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .frame(ui::dialog_frame(&theme))
                .show(ctx, |ui| {
                    ui.set_width(W);
                    if ui::dialog_header(ui, &theme, W, lang::t("Propiedades de la imagen")) {
                        props = false;
                    }

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.vertical(|ui| {
                            caption(ui, &theme, lang::t("Tamaño del lienzo"));
                            egui::Grid::new("props_size")
                                .num_columns(2)
                                .spacing(vec2(10.0, 8.0))
                                .show(ui, |ui| {
                                    ui.label(lang::t("Ancho"));
                                    ui.add(
                                        egui::DragValue::new(&mut w)
                                            .range(1.0..=8000.0)
                                            .suffix(" px"),
                                    );
                                    ui.end_row();
                                    ui.label(lang::t("Alto"));
                                    ui.add(
                                        egui::DragValue::new(&mut h)
                                            .range(1.0..=8000.0)
                                            .suffix(" px"),
                                    );
                                    ui.end_row();
                                });
                            // Es lo que más confunde de este diálogo en Paint:
                            // recorta o agranda el lienzo, no escala el dibujo.
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    lang::t("Recorta o agranda el lienzo. Para escalar el dibujo, usá Cambiar tamaño."),
                                )
                                .size(theme.font_size - 1.0)
                                .color(Color32::from(theme.text_dim)),
                            );

                            ui.add_space(14.0);
                            caption(ui, &theme, lang::t("Información"));
                            let iw = W - 28.0;
                            let bytes = cw * chh * 4;
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Actual"),
                                &format!("{cw} × {chh} px"),
                            );
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("En memoria"),
                                &if bytes >= 1 << 20 {
                                    format!("{:.1} MB", bytes as f32 / (1 << 20) as f32)
                                } else {
                                    format!("{} KB", bytes / 1024)
                                },
                            );
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Deshacer"),
                                &format!(
                                    "{} {} · {:.0} KB",
                                    self.doc.canvas.undo_len(),
                                    lang::t("pasos"),
                                    self.doc.canvas.undo_bytes() as f32 / 1024.0
                                ),
                            );
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Archivo"),
                                &self
                                    .path
                                    .as_ref()
                                    .and_then(|p| p.file_name())
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| lang::t("sin guardar").into()),
                            );
                        });
                        ui.add_space(14.0);
                    });

                    ui.add_space(14.0);
                    match ui::dialog_footer(ui, &theme, W, lang::t("Aceptar"), Some(lang::t("Cancelar"))) {
                        Some(true) => {
                            accept = true;
                            props = false;
                        }
                        Some(false) => props = false,
                        None => {}
                    }
                });

            self.dialogs.pw = w;
            self.dialogs.ph = h;
            if accept && self.check_size(w as usize, h as usize, ctx) {
                let bg = self.doc.color2;
                self.doc.settle();
                self.doc.canvas.resize_canvas(w as usize, h as usize, bg);
            }
        }
        self.dialogs.properties = props;

        let mut color = self.dialogs.color;
        if color {
            self.build_hs_texture(ctx);
            let hs = self.hs_tex.clone();
            let mut hsv = self.dialogs.hsv;
            let target = if self.picking_c1 {
                "Color 1"
            } else {
                "Color 2"
            };
            let mut add_custom = false;
            let mut accept = false;

            // Cabecera propia: la barra de título de egui mide el doble y centra
            // el texto como un cartel.
            egui::Window::new(format!("color_{target}"))
                // Sin esto egui los deja donde quedaron la última vez, y salían
                // fuera de la ventana.
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .constrain(true)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(Color32::from(theme.surface))
                        .stroke(egui::Stroke::new(1.0, Color32::from(theme.border_strong)))
                        .shadow(egui::Shadow {
                            offset: [0, 8],
                            blur: 28,
                            spread: 0,
                            color: Color32::from_black_alpha(56),
                        }),
                )
                .show(ctx, |ui| {
                    ui.set_width(560.0);

                    // --- cabecera ---
                    let (hd, _) = ui.allocate_exact_size(vec2(560.0, 34.0), Sense::hover());
                    ui.painter()
                        .rect_filled(hd, 0.0, Color32::from(theme.surface_alt));
                    ui.painter().line_segment(
                        [
                            Pos2::new(hd.left(), hd.bottom() - 0.5),
                            Pos2::new(hd.right(), hd.bottom() - 0.5),
                        ],
                        egui::Stroke::new(1.0, Color32::from(theme.border)),
                    );
                    ui.painter().text(
                        Pos2::new(hd.left() + 12.0, hd.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{} — {target}", lang::t("Modificar colores")),
                        egui::FontId::proportional(theme.font_size + 0.5),
                        theme.text.into(),
                    );
                    let xr = egui::Rect::from_center_size(
                        Pos2::new(hd.right() - 19.0, hd.center().y),
                        vec2(26.0, 26.0),
                    );
                    let xresp = ui.interact(xr, ui.id().with("cerrar_color"), Sense::click());
                    if xresp.hovered() {
                        ui.painter()
                            .rect_filled(xr, 2.0, Color32::from(theme.button_hover));
                    }
                    let st = egui::Stroke::new(1.2, Color32::from(theme.text_dim));
                    ui.painter().line_segment(
                        [xr.center() + vec2(-4.5, -4.5), xr.center() + vec2(4.5, 4.5)],
                        st,
                    );
                    ui.painter().line_segment(
                        [xr.center() + vec2(4.5, -4.5), xr.center() + vec2(-4.5, 4.5)],
                        st,
                    );
                    if xresp.clicked() {
                        color = false;
                    }

                    let srgb = ecolor::Hsva::new(hsv[0], hsv[1], hsv[2], 1.0).to_srgb();
                    let cur = Color32::from_rgb(srgb[0], srgb[1], srgb[2]);

                    // --- cuerpo ---
                    ui.add_space(12.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(12.0);

                        ui.vertical(|ui| {
                            caption(ui, &theme, lang::t("Colores básicos"));
                            for row in BASIC_COLORS.chunks(8) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                                    for c in row {
                                        let col = Color32::from_rgb(c[0], c[1], c[2]);
                                        if swatch(ui, &theme, Some(col), col == cur) {
                                            let h = ecolor::Hsva::from_srgb(*c);
                                            hsv = [h.h, h.s, h.v];
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                            }

                            ui.add_space(12.0);
                            caption(ui, &theme, lang::t("Colores personalizados"));
                            for row in 0..2 {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                                    for col in 0..8 {
                                        let c = self.custom_colors[row * 8 + col];
                                        if swatch(ui, &theme, c, c == Some(cur)) {
                                            if let Some(c) = c {
                                                let h =
                                                    ecolor::Hsva::from_srgb([c.r(), c.g(), c.b()]);
                                                hsv = [h.h, h.s, h.v];
                                            }
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                            }

                            ui.add_space(12.0);
                            caption(ui, &theme, lang::t("Elegido"));
                            let (pr, _) = ui.allocate_exact_size(vec2(74.0, 52.0), Sense::hover());
                            ui.painter().rect_filled(pr, 0.0, cur);
                            ui.painter().rect_stroke(
                                pr,
                                0.0,
                                egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                                egui::StrokeKind::Inside,
                            );
                            // El hex no está en el diálogo de Windows, y es lo
                            // primero que uno quiere copiar.
                            ui.painter().text(
                                Pos2::new(pr.left(), pr.bottom() + 4.0),
                                egui::Align2::LEFT_TOP,
                                format!("#{:02X}{:02X}{:02X}", srgb[0], srgb[1], srgb[2]),
                                egui::FontId::monospace(theme.font_size - 0.5),
                                theme.text_dim.into(),
                            );
                            ui.add_space(18.0);
                        });

                        ui.add_space(16.0);

                        ui.vertical(|ui| {
                            caption(ui, &theme, lang::t("Matiz y saturación"));
                            ui.horizontal(|ui| {
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(232.0, 184.0),
                                    Sense::click_and_drag(),
                                );
                                if let Some(t) = &hs {
                                    ui.painter().image(
                                        t.id(),
                                        rect,
                                        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                ui.painter().rect_stroke(
                                    rect,
                                    0.0,
                                    egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                                    egui::StrokeKind::Inside,
                                );
                                if resp.dragged() || resp.clicked() {
                                    if let Some(p) = resp.interact_pointer_pos() {
                                        hsv[0] =
                                            ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                                        hsv[1] = 1.0
                                            - ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                                    }
                                }
                                let c = Pos2::new(
                                    rect.left() + hsv[0] * rect.width(),
                                    rect.top() + (1.0 - hsv[1]) * rect.height(),
                                );
                                // Cruz abierta al medio: tapada no dejaría ver
                                // el color que se está eligiendo.
                                let w = egui::Stroke::new(1.0, Color32::WHITE);
                                for dx in [-7.0f32, 3.0] {
                                    ui.painter().line_segment(
                                        [Pos2::new(c.x + dx, c.y), Pos2::new(c.x + dx + 4.0, c.y)],
                                        w,
                                    );
                                }
                                for dy in [-7.0f32, 3.0] {
                                    ui.painter().line_segment(
                                        [Pos2::new(c.x, c.y + dy), Pos2::new(c.x, c.y + dy + 4.0)],
                                        w,
                                    );
                                }

                                ui.add_space(7.0);
                                let (bar, bresp) = ui.allocate_exact_size(
                                    vec2(18.0, 184.0),
                                    Sense::click_and_drag(),
                                );
                                const BANDS: usize = 48;
                                for i in 0..BANDS {
                                    let v = 1.0 - i as f32 / (BANDS - 1) as f32;
                                    let c = ecolor::Hsva::new(hsv[0], hsv[1], v, 1.0).to_srgb();
                                    let y = bar.top() + i as f32 * bar.height() / BANDS as f32;
                                    ui.painter().rect_filled(
                                        egui::Rect::from_min_size(
                                            Pos2::new(bar.left(), y),
                                            vec2(bar.width(), bar.height() / BANDS as f32 + 1.0),
                                        ),
                                        0.0,
                                        Color32::from_rgb(c[0], c[1], c[2]),
                                    );
                                }
                                ui.painter().rect_stroke(
                                    bar,
                                    0.0,
                                    egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                                    egui::StrokeKind::Inside,
                                );
                                if bresp.dragged() || bresp.clicked() {
                                    if let Some(p) = bresp.interact_pointer_pos() {
                                        hsv[2] = 1.0
                                            - ((p.y - bar.top()) / bar.height()).clamp(0.0, 1.0);
                                    }
                                }
                                let py = bar.top() + (1.0 - hsv[2]) * bar.height();
                                ui.painter().add(egui::Shape::convex_polygon(
                                    vec![
                                        Pos2::new(bar.right() + 2.0, py),
                                        Pos2::new(bar.right() + 9.0, py - 5.0),
                                        Pos2::new(bar.right() + 9.0, py + 5.0),
                                    ],
                                    Color32::from(theme.text),
                                    egui::Stroke::NONE,
                                ));
                                ui.add_space(12.0);
                            });

                            // Los seis campos en dos columnas, cada etiqueta
                            // pegada a lo suyo. Sueltos no se leía cuál era cuál.
                            ui.add_space(12.0);
                            let mut rgb = [srgb[0] as f32, srgb[1] as f32, srgb[2] as f32];
                            let mut rgb_touched = false;
                            egui::Grid::new("campos_color")
                                .num_columns(4)
                                .spacing(vec2(8.0, 6.0))
                                .show(ui, |ui| {
                                    // Windows numera matiz, saturación y luz de
                                    // 0 a 240, no de 0 a 255. Se respeta.
                                    let hsl = [lang::t("Matiz"), lang::t("Sat"), lang::t("Lum")];
                                    let rgbl = [lang::t("Rojo"), lang::t("Verde"), lang::t("Azul")];
                                    for i in 0..3 {
                                        ui.label(hsl[i]);
                                        let mut n = (hsv[i] * 240.0).round();
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut n)
                                                    .range(0.0..=240.0)
                                                    .speed(1.0),
                                            )
                                            .changed()
                                        {
                                            hsv[i] = (n / 240.0).clamp(0.0, 1.0);
                                        }
                                        ui.label(rgbl[i]);
                                        rgb_touched |= ui
                                            .add(
                                                egui::DragValue::new(&mut rgb[i])
                                                    .range(0.0..=255.0)
                                                    .speed(1.0),
                                            )
                                            .changed();
                                        ui.end_row();
                                    }
                                });
                            if rgb_touched {
                                let h = ecolor::Hsva::from_srgb([
                                    rgb[0] as u8,
                                    rgb[1] as u8,
                                    rgb[2] as u8,
                                ]);
                                hsv = [h.h, h.s, h.v];
                            }

                            ui.add_space(10.0);
                            if ui
                                .add_sized(
                                    vec2(257.0, 26.0),
                                    egui::Button::new(lang::t("Guardar en personalizados")),
                                )
                                .clicked()
                            {
                                add_custom = true;
                            }
                        });
                        ui.add_space(12.0);
                    });

                    // --- pie ---
                    ui.add_space(10.0);
                    let (ft, _) = ui.allocate_exact_size(vec2(560.0, 48.0), Sense::hover());
                    ui.painter()
                        .rect_filled(ft, 0.0, Color32::from(theme.surface_alt));
                    ui.painter().line_segment(
                        [
                            Pos2::new(ft.left(), ft.top() + 0.5),
                            Pos2::new(ft.right(), ft.top() + 0.5),
                        ],
                        egui::Stroke::new(1.0, Color32::from(theme.border)),
                    );
                    // Aceptar en color pleno y a la derecha: antes los dos
                    // botones eran iguales y no se sabía cuál era la acción.
                    let ok = egui::Rect::from_min_size(
                        Pos2::new(ft.right() - 12.0 - 84.0, ft.center().y - 14.0),
                        vec2(84.0, 28.0),
                    );
                    let cancel = egui::Rect::from_min_size(
                        Pos2::new(ok.left() - 8.0 - 84.0, ft.center().y - 14.0),
                        vec2(84.0, 28.0),
                    );
                    for (r, label, primary) in [
                        (ok, lang::t("Aceptar"), true),
                        (cancel, lang::t("Cancelar"), false),
                    ] {
                        let resp = ui.interact(r, ui.id().with(label), Sense::click());
                        let (bg, fg) = if primary {
                            (
                                Color32::from(theme.accent),
                                Color32::from(theme.accent_text),
                            )
                        } else if resp.hovered() {
                            (Color32::from(theme.button_hover), Color32::from(theme.text))
                        } else {
                            (Color32::from(theme.surface), Color32::from(theme.text))
                        };
                        ui.painter().rect_filled(r, theme.button_rounding, bg);
                        ui.painter().rect_stroke(
                            r,
                            theme.button_rounding,
                            egui::Stroke::new(
                                1.0,
                                if primary {
                                    Color32::from(theme.accent)
                                } else {
                                    Color32::from(theme.border)
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            egui::FontId::proportional(theme.font_size),
                            fg,
                        );
                        if resp.clicked() {
                            accept = primary;
                            color = false;
                        }
                    }
                });

            self.dialogs.hsv = hsv;
            let srgb = ecolor::Hsva::new(hsv[0], hsv[1], hsv[2], 1.0).to_srgb();
            let cur = Color32::from_rgb(srgb[0], srgb[1], srgb[2]);
            if add_custom && !self.custom_colors.contains(&Some(cur)) {
                match self.custom_colors.iter().position(|c| c.is_none()) {
                    Some(slot) => self.custom_colors[slot] = Some(cur),
                    // Llenos: corren todos una posición y el nuevo entra al
                    // final. Antes pisaba el primero, que es arbitrario — así
                    // sale siempre el más viejo y se ve cómo se hace el lugar.
                    None => {
                        self.custom_colors.rotate_left(1);
                        self.custom_colors[15] = Some(cur);
                    }
                }
            }
            if accept {
                if self.picking_c1 {
                    self.doc.color1 = cur;
                } else {
                    self.doc.color2 = cur;
                }
            }
        }
        self.dialogs.color = color;
        let mut fm = self.dialogs.file_menu;
        if fm {
            let mut pane = self.pane;
            let recent = self.recent.clone();
            let (cw, ch) = (self.doc.canvas.w, self.doc.canvas.h);
            let mut scale = self.export_scale;
            let mut new_size: Option<(usize, usize)> = None;
            let mut new_lang: Option<usize> = None;
            let mut switch_mode: Option<bool> = None;

            egui::Window::new("archivo_backstage")
                // Pegado bajo la pestaña Archivo, como en Paint.
                .anchor(egui::Align2::LEFT_TOP, [0.0, 50.0])
                .constrain(true)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(Color32::from(theme.surface))
                        .stroke(egui::Stroke::new(1.0, Color32::from(theme.border_strong)))
                        .shadow(egui::Shadow {
                            offset: [0, 10],
                            blur: 32,
                            spread: 0,
                            color: Color32::from_black_alpha(60),
                        }),
                )
                .show(ctx, |ui| {
                    ui.set_width(660.0);

                    // Cabecera del color de la pestaña Archivo.
                    let (hd, _) = ui.allocate_exact_size(vec2(660.0, 34.0), Sense::hover());
                    ui.painter()
                        .rect_filled(hd, 0.0, Color32::from(theme.file_tab));
                    ui.painter().text(
                        Pos2::new(hd.left() + 12.0, hd.center().y),
                        egui::Align2::LEFT_CENTER,
                        lang::t("Archivo"),
                        egui::FontId::proportional(theme.font_size + 0.5),
                        theme.file_tab_text.into(),
                    );
                    let xr = egui::Rect::from_center_size(
                        Pos2::new(hd.right() - 19.0, hd.center().y),
                        vec2(26.0, 26.0),
                    );
                    let xresp = ui.interact(xr, ui.id().with("cerrar_archivo"), Sense::click());
                    let st = egui::Stroke::new(1.3, Color32::from(theme.file_tab_text));
                    ui.painter().line_segment(
                        [xr.center() + vec2(-4.5, -4.5), xr.center() + vec2(4.5, 4.5)],
                        st,
                    );
                    ui.painter().line_segment(
                        [xr.center() + vec2(4.5, -4.5), xr.center() + vec2(-4.5, 4.5)],
                        st,
                    );
                    if xresp.clicked() {
                        fm = false;
                    }

                    ui.horizontal_top(|ui| {
                        // --- columna de comandos ---
                        ui.allocate_ui_with_layout(
                            vec2(250.0, 404.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add_space(6.0);

                                let mut item = |ui: &mut egui::Ui,
                                                icon: Icon,
                                                label: &str,
                                                sub: Option<Pane>,
                                                enabled: bool|
                                 -> bool {
                                    let (rect, resp) =
                                        ui.allocate_exact_size(vec2(250.0, 34.0), Sense::click());
                                    let active = sub.is_some() && sub == Some(pane);
                                    if active {
                                        ui.painter().rect_filled(
                                            rect,
                                            0.0,
                                            Color32::from(theme.button_active),
                                        );
                                        ui.painter().rect_filled(
                                            egui::Rect::from_min_size(rect.min, vec2(2.0, 34.0)),
                                            0.0,
                                            Color32::from(theme.accent),
                                        );
                                    } else if resp.hovered() && enabled {
                                        ui.painter().rect_filled(
                                            rect,
                                            0.0,
                                            Color32::from(theme.button_hover),
                                        );
                                    }
                                    // Pasar por encima ya cambia el panel: es lo
                                    // que hace que la mitad derecha sirva.
                                    if resp.hovered() {
                                        if let Some(pn) = sub {
                                            pane = pn;
                                        }
                                    }
                                    let col: Color32 = if enabled {
                                        theme.icon.into()
                                    } else {
                                        theme.text_dim.into()
                                    };
                                    ui::draw_icon(
                                        ui,
                                        egui::Rect::from_center_size(
                                            Pos2::new(rect.left() + 21.0, rect.center().y),
                                            vec2(18.0, 18.0),
                                        ),
                                        icon,
                                        col,
                                    );
                                    ui.painter().text(
                                        Pos2::new(rect.left() + 41.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        label,
                                        egui::FontId::proportional(theme.font_size + 0.5),
                                        if enabled { theme.text.into() } else { col },
                                    );
                                    if sub.is_some() {
                                        ui.painter().text(
                                            Pos2::new(rect.right() - 14.0, rect.center().y),
                                            egui::Align2::CENTER_CENTER,
                                            "›",
                                            egui::FontId::proportional(theme.font_size + 2.0),
                                            theme.text_dim.into(),
                                        );
                                    }
                                    enabled && resp.clicked()
                                };

                                let sep = |ui: &mut egui::Ui| {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(250.0, 13.0), Sense::hover());
                                    ui.painter().line_segment(
                                        [
                                            Pos2::new(r.left() + 12.0, r.center().y),
                                            Pos2::new(r.right() - 12.0, r.center().y),
                                        ],
                                        egui::Stroke::new(1.0, Color32::from(theme.border)),
                                    );
                                };

                                if item(
                                    ui,
                                    Icon::I(Ico::New),
                                    lang::t("Nuevo"),
                                    Some(Pane::New),
                                    true,
                                ) {
                                    pending.push(Cmd::New);
                                    fm = false;
                                }
                                if item(ui, Icon::I(Ico::Open), lang::t("Abrir…"), None, true) {
                                    pending.push(Cmd::Open);
                                    fm = false;
                                }
                                item(
                                    ui,
                                    Icon::I(Ico::Clock),
                                    lang::t("Recientes"),
                                    Some(Pane::Recent),
                                    true,
                                );

                                sep(ui);

                                if item(ui, Icon::I(Ico::Save), lang::t("Guardar"), None, true) {
                                    pending.push(Cmd::Save);
                                    fm = false;
                                }
                                if item(
                                    ui,
                                    Icon::I(Ico::Save),
                                    lang::t("Guardar como…"),
                                    None,
                                    true,
                                ) {
                                    pending.push(Cmd::SaveAs);
                                    fm = false;
                                }
                                item(
                                    ui,
                                    Icon::I(Ico::Export),
                                    lang::t("Exportar"),
                                    Some(Pane::Export),
                                    true,
                                );

                                sep(ui);

                                if item(
                                    ui,
                                    Icon::I(Ico::Copy),
                                    lang::t("Copiar imagen"),
                                    None,
                                    true,
                                ) {
                                    pending.push(Cmd::CopyImage);
                                    fm = false;
                                }
                                let has_path = self.path.is_some();
                                if item(
                                    ui,
                                    Icon::I(Ico::Reveal),
                                    lang::t("Mostrar en el explorador"),
                                    None,
                                    has_path,
                                ) {
                                    pending.push(Cmd::Reveal);
                                    fm = false;
                                }

                                sep(ui);

                                item(
                                    ui,
                                    Icon::I(Ico::Settings),
                                    lang::t("Configuración"),
                                    Some(Pane::Settings),
                                    true,
                                );

                                if item(ui, Icon::I(Ico::Info), lang::t("Propiedades…"), None, true)
                                {
                                    pending.push(Cmd::PropertiesDialog);
                                    fm = false;
                                }
                                if item(
                                    ui,
                                    Icon::I(Ico::Palette),
                                    lang::t("Acerca de Lienzo"),
                                    None,
                                    true,
                                ) {
                                    pending.push(Cmd::About);
                                    fm = false;
                                }
                                if item(ui, Icon::I(Ico::Exit), lang::t("Salir"), None, true) {
                                    pending.push(Cmd::Exit);
                                }
                            },
                        );

                        // --- panel derecho, contextual ---
                        let (pr, _) = ui.allocate_exact_size(vec2(410.0, 404.0), Sense::hover());
                        ui.painter()
                            .rect_filled(pr, 0.0, Color32::from(theme.surface_alt));
                        ui.painter().line_segment(
                            [
                                Pos2::new(pr.left() + 0.5, pr.top()),
                                Pos2::new(pr.left() + 0.5, pr.bottom()),
                            ],
                            egui::Stroke::new(1.0, Color32::from(theme.border)),
                        );

                        let mut inner = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(pr.shrink2(vec2(16.0, 14.0)))
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        let ui = &mut inner;

                        match pane {
                            Pane::Settings => {
                                // --- claro / oscuro ---
                                caption(ui, &theme, lang::t("Apariencia"));
                                ui.horizontal(|ui| {
                                    for (label, want_dark) in
                                        [(lang::t("Claro"), false), (lang::t("Oscuro"), true)]
                                    {
                                        let (r, resp) = ui
                                            .allocate_exact_size(vec2(182.0, 40.0), Sense::click());
                                        let on = theme.dark == want_dark;
                                        ui.painter().rect_filled(
                                            r,
                                            3.0,
                                            Color32::from(if on {
                                                theme.accent_soft
                                            } else {
                                                theme.surface
                                            }),
                                        );
                                        ui.painter().rect_stroke(
                                            r,
                                            3.0,
                                            egui::Stroke::new(
                                                1.0,
                                                Color32::from(if on {
                                                    theme.accent
                                                } else {
                                                    theme.border
                                                }),
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        // Una muestra del papel y la tinta de
                                        // ese modo, para no leer sólo la palabra.
                                        let sw = egui::Rect::from_center_size(
                                            Pos2::new(r.left() + 24.0, r.center().y),
                                            vec2(22.0, 22.0),
                                        );
                                        let (paper, ink) = if want_dark {
                                            (
                                                Color32::from_rgb(0x2b, 0x2b, 0x2b),
                                                Color32::from_rgb(0xe8, 0xe8, 0xe8),
                                            )
                                        } else {
                                            (Color32::WHITE, Color32::from_rgb(0x1a, 0x1a, 0x1a))
                                        };
                                        ui.painter().rect_filled(sw, 2.0, paper);
                                        ui.painter().rect_stroke(
                                            sw,
                                            2.0,
                                            egui::Stroke::new(
                                                1.0,
                                                Color32::from(theme.border_strong),
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().line_segment(
                                            [
                                                Pos2::new(sw.left() + 5.0, sw.center().y),
                                                Pos2::new(sw.right() - 5.0, sw.center().y),
                                            ],
                                            egui::Stroke::new(2.0, ink),
                                        );
                                        ui.painter().text(
                                            Pos2::new(r.left() + 46.0, r.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            label,
                                            egui::FontId::proportional(theme.font_size + 0.5),
                                            theme.text.into(),
                                        );
                                        if resp.clicked() && !on {
                                            switch_mode = Some(want_dark);
                                        }
                                    }
                                });

                                ui.add_space(16.0);

                                // --- idioma ---
                                caption(ui, &theme, lang::t("Idioma"));
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                    for (i, (_, native)) in lang::LANGS.iter().enumerate() {
                                        let (r, resp) = ui
                                            .allocate_exact_size(vec2(88.0, 30.0), Sense::click());
                                        let on = i == self.lang_idx;
                                        ui.painter().rect_filled(
                                            r,
                                            3.0,
                                            Color32::from(if on {
                                                theme.accent_soft
                                            } else {
                                                theme.surface
                                            }),
                                        );
                                        ui.painter().rect_stroke(
                                            r,
                                            3.0,
                                            egui::Stroke::new(
                                                1.0,
                                                Color32::from(if on {
                                                    theme.accent
                                                } else {
                                                    theme.border
                                                }),
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().text(
                                            r.center(),
                                            egui::Align2::CENTER_CENTER,
                                            *native,
                                            egui::FontId::proportional(theme.font_size + 0.5),
                                            theme.text.into(),
                                        );
                                        if resp.clicked() {
                                            new_lang = Some(i);
                                        }
                                    }
                                });

                                ui.add_space(16.0);

                                // --- temas ---
                                caption(ui, &theme, lang::t("Temas"));
                                // Una fila por familia, armada con la pareja
                                // declarada. Recortar « oscuro» del nombre no
                                // sirve: Lienzo y Lienzo Tinta son pareja y no
                                // comparten ni una palabra.
                                let names = theme::families(&self.themes, theme.dark);
                                let aqui = self.theme_idx;
                                let here = names
                                    .iter()
                                    .find(|(_, i)| {
                                        *i == aqui
                                            || self.themes[aqui].pair.as_deref()
                                                == Some(self.themes[*i].name.as_str())
                                    })
                                    .map(|(n, _)| n.clone())
                                    .unwrap_or_default();
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                    for (name, i) in names.iter() {
                                        let i = *i;
                                        let (r, resp) = ui
                                            .allocate_exact_size(vec2(182.0, 32.0), Sense::click());
                                        let on = *name == here;
                                        ui.painter().rect_filled(
                                            r,
                                            3.0,
                                            Color32::from(if on {
                                                theme.accent_soft
                                            } else {
                                                theme.surface
                                            }),
                                        );
                                        ui.painter().rect_stroke(
                                            r,
                                            3.0,
                                            egui::Stroke::new(
                                                1.0,
                                                Color32::from(if on {
                                                    theme.accent
                                                } else {
                                                    theme.border
                                                }),
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        // Punto del acento de *ese* tema: la
                                        // lista se lee de un vistazo sin probarlos.
                                        let dot = Pos2::new(r.left() + 15.0, r.center().y);
                                        ui.painter().circle_filled(
                                            dot,
                                            6.0,
                                            Color32::from(self.themes[i].accent),
                                        );
                                        ui.painter().text(
                                            Pos2::new(r.left() + 30.0, r.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            name,
                                            egui::FontId::proportional(theme.font_size + 0.5),
                                            theme.text.into(),
                                        );
                                        if resp.clicked() {
                                            pending.push(Cmd::SetTheme(i));
                                        }
                                    }
                                });
                            }
                            Pane::New => {
                                caption(ui, &theme, lang::t("Tamaño del lienzo"));
                                let all: Vec<(&str, usize, usize)> =
                                    std::iter::once((lang::t("Igual que ahora"), cw, ch))
                                        .chain(PRESETS.iter().map(|(n, w, h)| (lang::t(n), *w, *h)))
                                        .collect();
                                for row in all.chunks(2) {
                                    ui.horizontal(|ui| {
                                        for (name, w, h) in row {
                                            let (r, resp) = ui.allocate_exact_size(
                                                vec2(182.0, 42.0),
                                                Sense::click(),
                                            );
                                            let on = *w == cw && *h == ch;
                                            ui.painter().rect_filled(
                                                r,
                                                3.0,
                                                Color32::from(theme.surface),
                                            );
                                            ui.painter().rect_stroke(
                                                r,
                                                3.0,
                                                egui::Stroke::new(
                                                    1.0,
                                                    if on || resp.hovered() {
                                                        Color32::from(theme.accent)
                                                    } else {
                                                        Color32::from(theme.border)
                                                    },
                                                ),
                                                egui::StrokeKind::Inside,
                                            );
                                            ui.painter().text(
                                                Pos2::new(r.left() + 10.0, r.top() + 12.0),
                                                egui::Align2::LEFT_CENTER,
                                                name,
                                                egui::FontId::proportional(theme.font_size),
                                                theme.text.into(),
                                            );
                                            ui.painter().text(
                                                Pos2::new(r.left() + 10.0, r.bottom() - 12.0),
                                                egui::Align2::LEFT_CENTER,
                                                format!("{w} × {h}"),
                                                egui::FontId::proportional(theme.font_size - 1.0),
                                                theme.text_dim.into(),
                                            );
                                            if resp.clicked() {
                                                new_size = Some((*w, *h));
                                            }
                                        }
                                    });
                                    ui.add_space(6.0);
                                }
                            }

                            Pane::Recent => {
                                caption(ui, &theme, lang::t("Archivos recientes"));
                                if recent.is_empty() {
                                    ui.label(
                                        egui::RichText::new(lang::t(
                                            "Todavía no abriste ni guardaste ningún dibujo.",
                                        ))
                                        .size(theme.font_size)
                                        .color(Color32::from(theme.text_dim)),
                                    );
                                }
                                for (i, path) in recent.iter().enumerate() {
                                    let name = path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let (r, resp) =
                                        ui.allocate_exact_size(vec2(378.0, 30.0), Sense::click());
                                    if resp.hovered() {
                                        ui.painter().rect_filled(
                                            r,
                                            2.0,
                                            Color32::from(theme.button_hover),
                                        );
                                    }
                                    ui.painter().text(
                                        Pos2::new(r.left() + 8.0, r.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        format!("{}", i + 1),
                                        egui::FontId::proportional(theme.font_size - 1.0),
                                        theme.text_dim.into(),
                                    );
                                    ui.painter().text(
                                        Pos2::new(r.left() + 26.0, r.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        name,
                                        egui::FontId::proportional(theme.font_size),
                                        theme.text.into(),
                                    );
                                    if resp.clicked() {
                                        pending.push(Cmd::OpenRecent(i));
                                        fm = false;
                                    }
                                }
                            }

                            Pane::Export => {
                                caption(ui, &theme, lang::t("Escala de exportación"));
                                ui.horizontal(|ui| {
                                    for p in [50u32, 100, 200, 400] {
                                        if ui
                                            .selectable_label(scale == p, format!("{p} %"))
                                            .clicked()
                                        {
                                            scale = p;
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                                let (w, h) = (cw * scale as usize / 100, ch * scale as usize / 100);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}: {w} × {h} px",
                                        lang::t("Tamaño final")
                                    ))
                                    .size(theme.font_size)
                                    .color(Color32::from(theme.text_dim)),
                                );
                                ui.add_space(12.0);
                                // Guardar como sólo cambia el formato. Esto saca
                                // una copia a otra escala sin tocar el original.
                                if ui
                                    .add_sized(
                                        vec2(180.0, 30.0),
                                        egui::Button::new(lang::t("Exportar una copia…")),
                                    )
                                    .clicked()
                                {
                                    pending.push(Cmd::Export(scale));
                                    fm = false;
                                }
                            }
                        }
                    });
                });

            self.pane = pane;
            self.export_scale = scale;
            if let Some((w, h)) = new_size {
                pending.push(Cmd::NewSized(w, h));
                fm = false;
            }
            if let Some(i) = new_lang {
                self.lang_idx = i;
                lang::set(i);
            }
            // Claro/oscuro salta al tema pareja del que está puesto. Si ese tema
            // no declaró pareja, se cae al primero del modo pedido: es preferible
            // a que el interruptor no haga nada.
            // Claro/oscuro salta a la pareja **del tema puesto**, y a ninguna
            // otra. Antes, si el tema no declaraba pareja, caía en el primer
            // tema oscuro de la lista y te sacaba del estilo que elegiste.
            if let Some(want_dark) = switch_mode {
                let par = self.theme().pair.clone();
                if let Some(i) = par.and_then(|n| {
                    self.themes
                        .iter()
                        .position(|t| t.name == n && t.dark == want_dark)
                }) {
                    pending.push(Cmd::SetTheme(i));
                }
            }
        }
        self.dialogs.file_menu = fm;

        let mut about = self.dialogs.about;
        if about {
            const W: f32 = 360.0;
            egui::Window::new("about_dlg")
                // Sin esto egui los deja donde quedaron la última vez, y salían
                // fuera de la ventana.
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .constrain(true)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .frame(ui::dialog_frame(&theme))
                .show(ctx, |ui| {
                    ui.set_width(W);
                    if ui::dialog_header(ui, &theme, W, lang::t("Acerca de Lienzo")) {
                        about = false;
                    }

                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                        ui::app_icon(ui, r, theme.icon.into());
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("Lienzo")
                                .size(theme.font_size + 6.0)
                                .color(Color32::from(theme.text)),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {PACKAGE_VERSION}",
                                lang::t("Versión")
                            ))
                            .size(theme.font_size)
                            .color(Color32::from(theme.text_dim)),
                        );
                    });

                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.vertical(|ui| {
                            let iw = W - 36.0;
                            // Salen de Cargo.toml, no escritos acá: así el
                            // diálogo no puede desfasarse del paquete.
                            ui::info_row(ui, &theme, iw, lang::t("Versión"), PACKAGE_VERSION);
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Autor"),
                                env!("CARGO_PKG_AUTHORS"),
                            );
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Repositorio"),
                                env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://"),
                            );
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                "Web",
                                env!("CARGO_PKG_HOMEPAGE")
                                    .trim_start_matches("https://")
                                    .trim_end_matches('/'),
                            );
                            ui::info_row(ui, &theme, iw, lang::t("Licencia"), "MIT");
                            ui::info_row(ui, &theme, iw, lang::t("Tema"), &theme.name);
                            ui::info_row(
                                ui,
                                &theme,
                                iw,
                                lang::t("Temas instalados"),
                                &self.themes.len().to_string(),
                            );
                            ui::info_row(ui, &theme, iw, lang::t("Interfaz"), "Rust y egui");
                        });
                        ui.add_space(18.0);
                    });

                    ui.add_space(16.0);
                    if ui::dialog_footer(ui, &theme, W, lang::t("Cerrar"), None).is_some() {
                        about = false;
                    }
                });
        }
        self.dialogs.about = about;

        pending
    }

    fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_action.clone() else {
            return;
        };
        let choice = question(
            ctx,
            self.theme(),
            lang::t("Cambios sin guardar"),
            &format!(
                "{} «{}»",
                lang::t("¿Querés guardar los cambios?"),
                file_label(self.path.as_deref())
            ),
            [
                lang::t("Guardar"),
                lang::t("No guardar"),
                lang::t("Cancelar"),
            ],
        );
        match choice {
            Some(0) if self.save_current(ctx) => {
                self.pending_action = None;
                self.perform_action(action, ctx);
            }
            Some(1) => {
                self.pending_action = None;
                self.perform_action(action, ctx);
            }
            Some(2) => {
                self.pending_action = None;
                self.allow_close = false;
            }
            _ => {}
        }
    }

    // --------------------------------------------------------- recuperación

    /// Ofrece el dibujo de una ventana que se cerró de golpe.
    fn recovery_dialog(&mut self, ctx: &egui::Context) {
        let Some(found) = self.found.clone() else {
            return;
        };
        let choice = question(
            ctx,
            self.theme(),
            lang::t("Recuperar el dibujo"),
            lang::t("Lienzo se cerró sin guardar un dibujo. ¿Querés recuperarlo?"),
            [
                lang::t("Recuperar"),
                lang::t("Descartar"),
                lang::t("Más tarde"),
            ],
        );
        match choice {
            Some(0) => match self.load_project(&found, ctx) {
                Ok(path) => {
                    self.found = None;
                    self.reset_document_ui();
                    self.path = path;
                    self.flat_ok = false;
                    self.doc.canvas.touch();
                    self.status = lang::t("Dibujo recuperado").into();
                }
                Err(e) => self.fail("No pude recuperar", e),
            },
            Some(1) => {
                self.found = self.recovery.as_mut().and_then(|r| {
                    r.clear(true);
                    r.adopt()
                });
            }
            Some(2) => {
                self.found = None;
                self.recovery = recovery_dir().map(project::Recovery::new);
            }
            _ => {}
        }
    }

    /// Copia cada tanto lo que no está guardado, y borra la copia cuando sobra.
    fn autosave(&mut self, ctx: &egui::Context) {
        if self.found.is_some() {
            return;
        }
        let unsaved = self.doc.canvas.dirty_file;
        let rev = self.doc.canvas.rev;
        let Some(recovery) = self.recovery.as_mut() else {
            return;
        };
        if !unsaved {
            recovery.clear(false);
            return;
        }
        let due = recovery.due(rev);
        if due && !self.drawing {
            let project = self.project(self.path.clone());
            if let Some(recovery) = self.recovery.as_mut() {
                recovery.save(rev, project);
            }
        }
        // Sin esto una ventana quieta no vuelve a dibujarse y no copia nada.
        ctx.request_repaint_after(std::time::Duration::from_secs(5));
    }

    // --------------------------------------------------------------- capas

    fn layers_panel(&mut self, ctx: &egui::Context) {
        if !self.show_layers {
            return;
        }
        const W: f32 = 264.0;
        let theme = self.theme().clone();
        let active = self.doc.canvas.active();
        let mut layers: Vec<_> = self
            .doc
            .canvas
            .layers()
            .iter()
            .map(|l| (l.name.clone(), l.visible, l.opacity))
            .collect();
        let count = layers.len();
        let before = layers.clone();
        let mut select = None;
        let mut action: Option<fn(&mut App)> = None;
        let mut close = false;

        egui::Window::new("layers_panel")
            .default_pos(Pos2::new(
                ctx.content_rect().right() - W - 18.0,
                ctx.content_rect().bottom() - 330.0,
            ))
            // Sin tamaño egui supone 600 × 400 y la corre para que quepa.
            .default_size(vec2(W, 260.0))
            .constrain(true)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(ui::dialog_frame(&theme))
            .show(ctx, |ui| {
                ui.set_width(W);
                close = ui::dialog_header(ui, &theme, W, lang::t("Capas"));
                egui::Frame::NONE.inner_margin(10.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut button = |ui: &mut egui::Ui, icon, hint, on, f: fn(&mut App)| {
                            let b = ui.add_enabled(on, egui::Button::new(icon));
                            if b.on_hover_text(hint).clicked() {
                                action = Some(f);
                            }
                        };
                        button(ui, "➕", lang::t("Agregar capa"), true, |a| {
                            a.new_layer(false);
                        });
                        button(ui, "🗐", lang::t("Duplicar capa"), true, |a| {
                            a.new_layer(true);
                        });
                        button(ui, "⬆", lang::t("Subir capa"), active + 1 < count, |a| {
                            a.doc.canvas.move_layer(true);
                        });
                        button(ui, "⬇", lang::t("Bajar capa"), active > 0, |a| {
                            a.doc.canvas.move_layer(false);
                        });
                        button(
                            ui,
                            "⤵",
                            lang::t("Unir con la de abajo"),
                            self.doc.canvas.can_merge_down(),
                            |a| a.doc.canvas.merge_down(),
                        );
                        button(ui, "🗑", lang::t("Borrar capa"), count > 1, |a| {
                            a.doc.canvas.remove_layer();
                        });
                    });
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .show(ui, |ui| {
                            // La de arriba primero, como se ven apiladas.
                            for (i, (name, visible, _)) in layers.iter_mut().enumerate().rev() {
                                ui.horizontal(|ui| {
                                    ui.checkbox(visible, "")
                                        .on_hover_text(lang::t("Mostrar u ocultar"));
                                    let label = egui::RichText::new(layer_label(name))
                                        .color(Color32::from(theme.text));
                                    let row = egui::Button::selectable(i == active, label)
                                        .min_size(vec2(ui.available_width(), 24.0))
                                        .truncate();
                                    if ui.add(row).clicked() {
                                        select = Some(i);
                                    }
                                });
                            }
                        });
                    ui.add_space(6.0);
                    let (name, _, opacity) = &mut layers[active];
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .char_limit(40)
                            .hint_text(lang::t("Fondo"))
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        ui.label(lang::t("Opacidad"));
                        ui.add(egui::Slider::new(opacity, 0..=100).suffix("%"));
                    });
                });
            });

        for (i, (new, old)) in layers.into_iter().zip(&before).enumerate() {
            if new != *old {
                self.settle_all(ctx);
                self.doc.canvas.set_layer(i, new.0, new.1, new.2);
            }
        }
        if let Some(i) = select.filter(|i| *i != active) {
            self.settle_all(ctx);
            self.doc.canvas.select_layer(i);
        }
        if let Some(f) = action {
            self.settle_all(ctx);
            f(self);
        }
        self.show_layers &= !close;
    }

    /// Lo que flota pertenece a la capa activa: se baja antes de tocarlas.
    fn settle_all(&mut self, ctx: &egui::Context) {
        self.commit_text(ctx);
        self.doc.settle();
    }

    fn new_layer(&mut self, copy: bool) {
        let c = &mut self.doc.canvas;
        let n = c.layers().len() + 1;
        if !canvas::layers_fit(c.w, c.h, n) {
            self.status = lang::t("No hay memoria para otra capa").into();
            return;
        }
        let name = format!("{} {n}", lang::t("Capa"));
        if copy {
            c.duplicate_layer(name);
        } else {
            c.add_layer(name);
        }
    }

    fn thumbnail(&mut self, ctx: &egui::Context) {
        if !self.show_thumbnail {
            return;
        }
        let theme = self.theme().clone();
        let Some(tex) = self.tex.as_ref() else { return };
        let id = tex.id();
        let (w, h) = (self.doc.canvas.w as f32, self.doc.canvas.h as f32);
        // La miniatura no usa un "pozo" fijo: en dibujos panorámicos dejaba
        // bandas grandes arriba y abajo que parecían un segundo lienzo. La
        // tarjeta se ajusta a la proporción real y conserva sólo un marco fino.
        const W: f32 = 264.0;
        const PW: f32 = 232.0;
        const MIN_PH: f32 = 86.0;
        const MAX_PH: f32 = 154.0;
        let ph = (PW * h / w).clamp(MIN_PH, MAX_PH);
        let scale = (PW / w).min(ph / h).min(1.0);
        let image_size = vec2((w * scale).max(1.0), (h * scale).max(1.0));
        let well_size = image_size + vec2(12.0, 12.0);
        let mut close = false;

        egui::Window::new("thumbnail_panel")
            .default_pos(Pos2::new(
                ctx.content_rect().right() - W - 18.0,
                ctx.content_rect().top() + 132.0,
            ))
            .default_size(vec2(W, 240.0))
            .constrain(true)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(ui::dialog_frame(&theme))
            .show(ctx, |ui| {
                ui.set_width(W);
                if ui::dialog_header(ui, &theme, W, lang::t("Miniatura")) {
                    close = true;
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(((W - well_size.x) * 0.5).max(0.0));
                    let (well, _) = ui.allocate_exact_size(well_size, Sense::hover());
                    ui.painter()
                        .rect_filled(well, 4.0, Color32::from(theme.surface_alt));
                    ui.painter().rect_stroke(
                        well,
                        4.0,
                        egui::Stroke::new(1.0, Color32::from(theme.border)),
                        egui::StrokeKind::Inside,
                    );
                    let rect = well.shrink(6.0);
                    self.paint_checker(ui, rect);
                    ui.painter().image(
                        id,
                        rect,
                        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        rect,
                        2.0,
                        egui::Stroke::new(1.0, Color32::from(theme.border)),
                        egui::StrokeKind::Inside,
                    );
                    ui.add_space(((W - well_size.x) * 0.5).max(0.0));
                });

                ui.add_space(10.0);
                let (footer, _) = ui.allocate_exact_size(vec2(W, 28.0), Sense::hover());
                ui.painter()
                    .rect_filled(footer, 3.0, Color32::from(theme.surface_alt));
                ui.painter().line_segment(
                    [footer.left_top(), footer.right_top()],
                    egui::Stroke::new(1.0, Color32::from(theme.border)),
                );
                ui.painter().text(
                    Pos2::new(footer.left() + 12.0, footer.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{} × {} px", self.doc.canvas.w, self.doc.canvas.h),
                    egui::FontId::proportional(theme.font_size - 0.5),
                    Color32::from(theme.text_dim),
                );
                ui.painter().text(
                    Pos2::new(footer.right() - 12.0, footer.center().y),
                    egui::Align2::RIGHT_CENTER,
                    format!("{}%", (self.zoom() * 100.0).round() as i32),
                    egui::FontId::proportional(theme.font_size - 0.5),
                    Color32::from(theme.text),
                );
            });
        if close {
            self.show_thumbnail = false;
        }
    }

    /// El cuadro de texto flotante. Va sobre un `TextEdit` de verdad y no sobre
    /// eventos crudos: egui sólo activa el IME cuando un `TextEdit` con foco lo
    /// pide, y sin IME macOS **no entrega ningún evento de tecla muerta**, así
    /// que las tildes dejarían de funcionar.
    /// El cuadro sobre el lienzo: el texto en vivo, el marco de hormigas y las
    /// ocho manijas.
    ///
    /// El campo de edición es un `TextEdit` de egui **sin marco y sin fondo**,
    /// no un control gris flotando: así se ve el dibujo debajo mientras
    /// escribís, y de paso heredamos cursor, selección, flechas, Ctrl+A y —lo
    /// que más importa acá— las teclas muertas de los acentos y la ñ.
    fn text_overlay(&mut self, ctx: &egui::Context, origin: egui::Rect, zoom: f32) {
        let Some(mut tb) = self.text_box.take() else {
            return;
        };
        let theme = self.theme().clone();
        let scr = |x: f32, y: f32| Pos2::new(origin.left() + x * zoom, origin.top() + y * zoom);
        let r = egui::Rect::from_min_max(scr(tb.x, tb.y), scr(tb.x + tb.w, tb.y + tb.h));

        let ink = self.doc.color1;
        let paper = self.doc.color2;

        egui::Area::new(egui::Id::new("cuadro_texto"))
            .order(egui::Order::Foreground)
            .fixed_pos(r.min)
            .show(ctx, |ui| {
                if tb.opaque {
                    ui.painter().rect_filled(r, 0.0, paper);
                }
                ui.set_max_width(r.width());
                // La fuente se resuelve antes: `multiline` toma prestado el
                // texto, y `tb` no puede estar prestado de las dos formas.
                let font = text::font_id(&tb, ctx, zoom);
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut tb.s)
                        // Sin marco ni relleno: el fondo lo pintamos nosotros
                        // sólo cuando el cuadro es opaco, así el dibujo se ve
                        // debajo mientras escribís.
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_width(r.width())
                        .desired_rows(1)
                        .font(font)
                        .text_color(ink),
                );
                resp.request_focus();
            });

        // Marco y manijas van en su propia capa, encima del campo.
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("marco_texto"),
        ));
        // Hormigas en marcha: el guion corre con el reloj, así que el borde se
        // distingue de cualquier cosa que haya pintada debajo.
        let t = ctx.input(|i| i.time) as f32;
        let offset = (t * 16.0) % 8.0;
        let s_ants = egui::Stroke::new(1.0, Color32::from(theme.text));
        let corners = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ];
        for i in 0..4 {
            p.extend(egui::Shape::dashed_line_with_offset(
                &[corners[i], corners[(i + 1) % 4]],
                s_ants,
                &[4.0],
                &[4.0],
                offset,
            ));
        }
        ctx.request_repaint();

        for (hx, hy) in T_HANDLES {
            let c = Pos2::new(r.left() + hx * r.width(), r.top() + hy * r.height());
            let hr = egui::Rect::from_center_size(c, vec2(7.0, 7.0));
            p.rect_filled(hr, 0.0, Color32::WHITE);
            p.rect_stroke(
                hr,
                0.0,
                egui::Stroke::new(1.0, Color32::from(theme.border_strong)),
                egui::StrokeKind::Inside,
            );
        }

        self.text_box = Some(tb);
    }
}

/// El radio de agarre de las manijas de la selección, en píxeles de pantalla.
const GRAB: f32 = 7.0;

/// El lado máximo de una textura en esta placa de video.
fn max_side(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side)
}

/// Las ocho manijas del cuadro de texto, en coordenadas de la caja: 0 es un
/// borde y 1 el opuesto. Con 0.5 ese eje no se mueve, así que redimensionar es
/// una sola cuenta para las ocho en vez de ocho casos distintos.
const T_HANDLES: [(f32, f32); 8] = [
    (0.0, 0.0),
    (0.5, 0.0),
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (0.0, 0.5),
];

/// Qué se está arrastrando del cuadro de texto.
#[derive(Clone, Copy, PartialEq, Debug)]
enum TGrab {
    /// Dibujando uno nuevo.
    New,
    /// Moviéndolo entero por el borde.
    Move,
    /// Estirándolo por una de las ocho manijas.
    Handle(usize),
}

impl eframe::App for App {
    /// Lienzo persiste sus preferencias explícitamente en `Ajustes`; la
    /// memoria de egui contiene sólo estado visual efímero (menús, paneles y
    /// posiciones) y no debe sobrevivir a una actualización.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    /// eframe lo llama cada tanto y al cerrar.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let c = |v: Color32| [v.r(), v.g(), v.b()];
        eframe::set_value(
            storage,
            AJUSTES,
            &Ajustes {
                tema: self.theme().name.clone(),
                idioma: lang::LANGS[self.lang_idx].0.to_string(),
                color1: c(self.doc.color1),
                color2: c(self.doc.color2),
                personalizados: self.custom_colors.iter().map(|o| o.map(c)).collect(),
                paso_zoom: self.zoom_step,
            },
        );
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let settled = self.allow_close || !self.has_unsaved_changes();
        if let Some(recovery) = self.recovery.as_mut() {
            if settled && self.found.is_none() {
                recovery.clear(true);
            }
        }
    }

    /// El de fábrica es `(12, 12, 12, 180)` — casi negro. Con un tema claro,
    /// cualquier zona que no cubra un panel se ve como una banda negra.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::from(self.theme().window).to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.has_unsaved_changes()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialogs.close_all();
            self.pending_action = Some(PendingAction::Exit);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.title()));

        if let Some(path) = self.startup.take() {
            self.open_path(&path, &ctx);
        }
        let dropped = ctx.input(|i| Some(i.raw.dropped_files.first()?.path().to_path_buf()));
        if let Some(path) = dropped {
            if self.pending_action.is_none() && self.found.is_none() {
                self.request_action(PendingAction::Open(path), &ctx);
            }
        }
        self.autosave(&ctx);

        for c in self.keyboard(&ctx) {
            self.apply(c, &ctx);
        }

        // Cambiar de herramienta con el cuadro abierto lo confirma. Si no, la
        // caja se quedaría flotando y la pestaña contextual también, mostrando
        // controles de fuente mientras dibujás con el lápiz.
        if self.text_box.is_some() && self.doc.tool != Tool::Text {
            self.commit_text(&ctx);
        }

        self.sync_texture(&ctx);
        self.sync_sel_texture(&ctx);

        // Los necesita la barra de estado, que ahora va antes que todo.
        let zoom = self.zoom();
        let theme = self.theme().clone();

        // La barra de estado se arma antes que el resto: en egui el primer
        // panel de abajo es el que queda pegado al borde de la ventana. Yendo
        // después, la paleta de XP le quedaba *debajo*, al revés que en Paint.
        if self.show_status && !self.canvas_only {
            egui::Panel::bottom("estado")
                .exact_size(28.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(22.0);
                        ui.add_space(4.0);
                        if ui
                            .selectable_label(
                                self.show_layers,
                                egui::RichText::new(lang::t("Capas"))
                                    .color(Color32::from(theme.text)),
                            )
                            .clicked()
                        {
                            self.show_layers = !self.show_layers;
                        }
                        ui.separator();
                        ui.label(&self.position);
                        ui.label(&self.status);
                        if let Some(s) = &self.doc.sel {
                            ui.separator();
                            ui.label(format!("{} × {} px", s.r.w, s.r.h));
                        }
                        // El grosor, a mano y con **todos** los valores: arriba la
                        // cinta ofrece cuatro y nada más. Repetir esos cuatro acá
                        // abajo no agregaría nada; el motor acepta cualquier ancho.
                        //
                        // Siempre a la vista, apagado con las herramientas que no
                        // llevan grosor —bote, cuentagotas, lupa, selección—, igual
                        // que Paint apaga su botón Tamaño. Escondiéndolo del todo no
                        // se encuentra nunca: quien tomó el bote no sabe que existe.
                        //
                        // En XP ya vive en la caja de opciones y en SW en el lector,
                        // así que ahí sería el tercer sitio para lo mismo.
                        if !matches!(theme.chrome, theme::Chrome::Palette | theme::Chrome::Holo) {
                            let usa = matches!(
                                self.doc.tool,
                                Tool::Pencil | Tool::Brush | Tool::Eraser | Tool::Shape
                            );
                            ui.separator();
                            ui.add_enabled(usa, egui::Label::new(lang::t("Grosor")));
                            // La muestra al ancho real, topada al alto de la barra.
                            let (r, _) = ui.allocate_exact_size(vec2(30.0, 20.0), Sense::hover());
                            ui.painter().line_segment(
                                [
                                    Pos2::new(r.left() + 5.0, r.center().y),
                                    Pos2::new(r.right() - 5.0, r.center().y),
                                ],
                                egui::Stroke::new(
                                    self.doc.width.min(16.0),
                                    Color32::from(if usa { theme.text } else { theme.text_dim }),
                                ),
                            );
                            // La goma llega más lejos: borrar de a 50 px es lento.
                            let tope = if self.doc.tool == Tool::Eraser {
                                100.0
                            } else {
                                50.0
                            };
                            ui.add_enabled_ui(usa, |ui| {
                                ui.add_sized(
                                    vec2(128.0, 18.0),
                                    egui::Slider::new(&mut self.doc.width, 1.0..=tope)
                                        .step_by(1.0)
                                        .suffix(" px")
                                        .fixed_decimals(0),
                                );
                            });
                        }
                        // En el chrome de macOS la derecha de la barra queda vacía:
                        // el tamaño ya está en el título y el zoom en la barra de
                        // herramientas, y repetirlos abajo es decirlos dos veces.
                        if theme.chrome == theme::Chrome::Mac {
                            return;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(4.0);
                            if ui.small_button("+").clicked() {
                                self.adjust_zoom(1.0);
                            }
                            // El deslizador y el campo representan el porcentaje
                            // real. Así 137% es tan válido como los presets 100 o
                            // 200, y el cambio se ve al instante sobre el lienzo.
                            let mut percent = self.zoom * 100.0;
                            if ui
                                .add_sized(
                                    vec2(110.0, 18.0),
                                    egui::Slider::new(
                                        &mut percent,
                                        (MIN_ZOOM * 100.0)..=(MAX_ZOOM * 100.0),
                                    )
                                    .logarithmic(true)
                                    .show_value(false),
                                )
                                .changed()
                            {
                                self.zoom = (percent / 100.0).clamp(MIN_ZOOM, MAX_ZOOM);
                            }
                            if ui.small_button("−").clicked() {
                                self.adjust_zoom(-1.0);
                            }
                            let mut typed_percent = self.zoom * 100.0;
                            if ui
                                .add_sized(
                                    vec2(68.0, 18.0),
                                    egui::DragValue::new(&mut typed_percent)
                                        .range((MIN_ZOOM * 100.0)..=(MAX_ZOOM * 100.0))
                                        .speed(self.zoom_step * 100.0)
                                        .suffix("%")
                                        .max_decimals(1),
                                )
                                .changed()
                            {
                                self.zoom = (typed_percent / 100.0).clamp(MIN_ZOOM, MAX_ZOOM);
                            }
                            let step_label = format!("±{:.0}%", self.zoom_step * 100.0);
                            let mut step_edit_id = None;
                            let (step_menu_response, _) =
                                egui::containers::menu::MenuButton::new(
                                egui::RichText::new(step_label).strong(),
                            )
                            .config(
                                egui::containers::menu::MenuConfig::new()
                                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                            )
                            .ui(ui, |ui| {
                                ui.set_min_width(190.0);
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                ui.label(
                                    egui::RichText::new(lang::t("Paso de zoom").to_uppercase())
                                        .small()
                                        .strong()
                                        .color(Color32::from(theme.text_dim)),
                                );

                                egui::Frame::NONE
                                    .fill(Color32::from(theme.button))
                                    .stroke(egui::Stroke::new(
                                        1.0,
                                        Color32::from(theme.button_border),
                                    ))
                                    .corner_radius(theme.button_rounding)
                                    .inner_margin(egui::Margin::symmetric(4, 4))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            if ui
                                                .add_sized(vec2(32.0, 28.0), egui::Button::new("−"))
                                                .clicked()
                                            {
                                                self.zoom_step = (self.zoom_step - 0.01).max(0.01);
                                                self.zoom_step_text =
                                                    format!("{:.0}", self.zoom_step * 100.0);
                                            }
                                            egui::Frame::NONE
                                                .fill(Color32::from(theme.surface))
                                                .stroke(egui::Stroke::new(
                                                    1.0,
                                                    Color32::from(theme.button_border),
                                                ))
                                                .corner_radius(0.0)
                                                .inner_margin(egui::Margin::symmetric(6, 2))
                                                .show(ui, |ui| {
                                                    ui.spacing_mut().item_spacing.x = 2.0;
                                                    ui.allocate_ui_with_layout(
                                                        vec2(80.0, 24.0),
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        )
                                                        .with_main_align(egui::Align::Center),
                                                        |ui| {
                                                            let response =
                                                                ui.add_sized(
                                                                    vec2(48.0, 24.0),
                                                                    egui::TextEdit::singleline(
                                                                        &mut self.zoom_step_text,
                                                                    )
                                                                    .id(egui::Id::new(
                                                                        ZOOM_STEP_EDIT_ID,
                                                                    ))
                                                                    .frame(egui::Frame::NONE)
                                                                    .char_limit(6)
                                                                    .horizontal_align(
                                                                        egui::Align::RIGHT,
                                                                    )
                                                                    .vertical_align(
                                                                        egui::Align::Center,
                                                                    ),
                                                                );
                                                            step_edit_id = Some(response.id);
                                                            if response.gained_focus() {
                                                                let mut state =
                                                                    egui::TextEdit::load_state(
                                                                        ui.ctx(),
                                                                        response.id,
                                                                    )
                                                                    .unwrap_or_default();
                                                                state.cursor.set_char_range(Some(
                                                                    egui::text::CCursorRange::two(
                                                                        egui::text::CCursor::default(),
                                                                        egui::text::CCursor::new(
                                                                            self.zoom_step_text
                                                                                .chars()
                                                                                .count(),
                                                                        ),
                                                                    ),
                                                                ));
                                                                state.store(ui.ctx(), response.id);
                                                            }
                                                            ui.label(
                                                                egui::RichText::new("%").color(
                                                                    Color32::from(theme.text_dim),
                                                                ),
                                                            );
                                                            if response.changed() {
                                                                if let Some(step) =
                                                                    zoom_step_from_percent(
                                                                        &self.zoom_step_text,
                                                                    )
                                                                {
                                                                    self.zoom_step = step;
                                                                }
                                                            }
                                                            if response.lost_focus()
                                                                && zoom_step_from_percent(
                                                                    &self.zoom_step_text,
                                                                )
                                                                .is_none()
                                                            {
                                                                self.zoom_step_text = format!(
                                                                    "{:.0}",
                                                                    self.zoom_step * 100.0
                                                                );
                                                            }
                                                        },
                                                    );
                                                });
                                            if ui
                                                .add_sized(vec2(32.0, 28.0), egui::Button::new("+"))
                                                .clicked()
                                            {
                                                self.zoom_step = (self.zoom_step + 0.01)
                                                    .min(MAX_ZOOM - MIN_ZOOM);
                                                self.zoom_step_text =
                                                    format!("{:.0}", self.zoom_step * 100.0);
                                            }
                                        });
                                    });

                                ui.separator();
                                if ui
                                    .add_sized(
                                        vec2(ui.available_width(), 26.0),
                                        egui::Button::new(format!("↺  {}", lang::t("Restablecer")))
                                            .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.zoom_step = DEFAULT_ZOOM_STEP;
                                    self.zoom_step_text =
                                        format!("{:.0}", DEFAULT_ZOOM_STEP * 100.0);
                                    ui.close();
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    if zoom_step_from_percent(&self.zoom_step_text).is_none() {
                                        self.zoom_step_text =
                                            format!("{:.0}", self.zoom_step * 100.0);
                                    }
                                    ui.close();
                                }
                            });
                            if step_menu_response.clicked() {
                                if let Some(id) = step_edit_id {
                                    ui.memory_mut(|memory| memory.request_focus(id));
                                }
                            }
                            ui.separator();
                            // Lo que va a pesar el PNG, aproximado por los píxeles
                            // crudos: da la escala sin tener que comprimir nada.
                            let bytes = self.doc.canvas.w * self.doc.canvas.h * 4;
                            ui.label(if bytes >= 1 << 20 {
                                format!("{:.1} MB", bytes as f32 / (1 << 20) as f32)
                            } else {
                                format!("{} KB", bytes / 1024)
                            });
                            ui.separator();
                            ui.label(format!("{} × {} px", self.doc.canvas.w, self.doc.canvas.h));
                        });
                    });
                });
        }

        if !self.canvas_only {
            let names = theme::families(&self.themes, theme.dark);

            let out = ui::chrome(
                ui,
                &mut self.doc,
                &theme,
                &names,
                UiIn {
                    tab: self.tab,
                    picking_c1: self.picking_c1,
                    show_rulers: self.show_rulers,
                    show_grid: self.show_grid,
                    show_status: self.show_status,
                    show_thumbnail: self.show_thumbnail,
                    show_layers: self.show_layers,
                    zoom,
                    qat: self.qat,
                    qat_below: self.qat_below,
                    ribbon_min: self.ribbon_min,
                    theme_idx: self.theme_idx,
                    // La cinta tiene lugar para diez; el resto vive sólo en el diálogo.
                    custom: std::array::from_fn(|i| self.custom_colors[i]),
                },
                self.text_box.as_mut(),
            );
            self.picking_c1 = out.picking_c1;
            // Todos los que se anclan a un botón. El de acceso rápido faltaba acá,
            // así que se abría con el ancla del menú anterior —o en el origen— y
            // caía en medio del lienzo.
            if out.open_paste_menu
                || out.open_select_menu
                || out.open_brushes
                || out.open_outline_menu
                || out.open_fill_menu
                || out.open_rotate_menu
                || out.open_size_menu
                || out.open_theme_menu
                || out.open_qat_menu
            {
                self.menu_anchor = out.menu_anchor;
            }
            if let Some(t) = out.set_tab {
                self.tab = t;
            }
            if out.open_qat_menu {
                self.dialogs.qat_menu = true;
            }
            if out.open_settings {
                self.pane = Pane::Settings;
                self.dialogs.file_menu = true;
            }
            if out.open_paste_menu {
                self.dialogs.paste_menu = true;
            }
            if out.open_brushes {
                self.dialogs.brushes = true;
            }
            if out.open_outline_menu {
                self.dialogs.outline_menu = true;
            }
            if out.open_fill_menu {
                self.dialogs.fill_menu = true;
            }
            if out.open_rotate_menu {
                self.dialogs.rotate_menu = true;
            }
            if out.open_size_menu {
                self.dialogs.size_menu = true;
            }
            if out.open_theme_menu {
                self.dialogs.theme_menu = true;
            }
            if out.open_select_menu {
                self.dialogs.select_menu = true;
            }
            if out.open_file_menu {
                self.dialogs.file_menu = true;
            }
            if out.open_color_dialog {
                let c = if self.picking_c1 {
                    self.doc.color1
                } else {
                    self.doc.color2
                };
                let h = ecolor::Hsva::from_srgb([c.r(), c.g(), c.b()]);
                self.dialogs.hsv = [h.h, h.s, h.v];
                self.dialogs.color = true;
            }
            for c in out.cmds {
                self.apply(c, &ctx);
            }
        }

        // Barra de estado.
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.canvas_area(ui);
                if self.text_box.is_some() {
                    let origin = self.canvas_rect;
                    self.text_overlay(&ctx, origin, zoom);
                }
            });

        // Lo que va **encima** del lienzo y no en un panel: la píldora de
        // GNOME y la consola de SW. Si les diéramos un panel les comería
        // espacio al lienzo, que es justo lo que los dos temas evitan.
        if !self.canvas_only && matches!(theme.chrome, theme::Chrome::Gnome | theme::Chrome::Holo) {
            let mut pill = ui::UiOut::new(ui::UiIn {
                tab: self.tab,
                picking_c1: self.picking_c1,
                show_rulers: self.show_rulers,
                show_grid: self.show_grid,
                show_status: self.show_status,
                show_thumbnail: self.show_thumbnail,
                show_layers: self.show_layers,
                zoom,
                qat: self.qat,
                qat_below: self.qat_below,
                ribbon_min: self.ribbon_min,
                theme_idx: self.theme_idx,
                custom: std::array::from_fn(|i| self.custom_colors[i]),
            });
            match theme.chrome {
                theme::Chrome::Gnome => ui::gnome_pill(&ctx, &theme, &mut self.doc, &mut pill),
                _ => ui::holo_overlay(&ctx, &theme, &mut self.doc, &mut pill),
            }
            self.picking_c1 = pill.picking_c1;
            if pill.open_color_dialog {
                self.dialogs.color = true;
            }
            // Archivo y Configuración también salen por acá. Estaban puestos y
            // nadie los leía: el mismo error que dejó muerto el menú de acceso
            // rápido hace unas semanas —una bandera que se enciende y se tira—.
            if pill.open_file_menu {
                self.dialogs.file_menu = true;
            }
            if pill.open_settings {
                self.pane = Pane::Settings;
                self.dialogs.file_menu = true;
            }
            for c in pill.cmds {
                self.apply(c, &ctx);
            }
        }

        for c in self.dialogs(&ctx) {
            self.apply(c, &ctx);
        }
        if !self.canvas_only {
            self.thumbnail(&ctx);
            self.layers_panel(&ctx);
        }
        self.unsaved_dialog(&ctx);
        self.recovery_dialog(&ctx);
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("soltar"));
            let p = ctx.layer_painter(layer);
            p.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            p.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                lang::t("Soltá la imagen para abrirla"),
                egui::FontId::proportional(24.0),
                Color32::WHITE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_se_compone_sobre_blanco() {
        assert_eq!(opaque_rgba(&[255, 0, 0, 0]), Color32::WHITE);
        assert_eq!(opaque_rgba(&[0, 0, 0, 255]), Color32::BLACK);
        assert_eq!(
            opaque_rgba(&[255, 0, 0, 128]),
            Color32::from_rgb(255, 127, 127)
        );
    }

    #[test]
    fn ctrl_v_global_solo_pega_con_lienzo_enfocado() {
        assert!(!is_system_paste_pressed(false, false, true, false));
        assert!(is_system_paste_pressed(true, false, true, false));
        assert!(!is_system_paste_pressed(true, false, true, true));
        // Al volver de otra aplicación, la pulsación recordada no era nuestra.
        assert!(!is_system_paste_pressed(true, true, true, false));
    }

    #[test]
    fn zoom_configurable_respeta_los_limites() {
        assert_eq!(zoom_adjust(1.0, 0.25, 1.0), 1.25);
        assert_eq!(zoom_adjust(1.0, 0.25, -1.0), 0.75);
        assert_eq!(zoom_adjust(MIN_ZOOM, 0.25, -1.0), MIN_ZOOM);
        assert_eq!(zoom_adjust(MAX_ZOOM, 0.25, 1.0), MAX_ZOOM);
        assert_eq!(zoom_adjust(1.0, 0.0, 1.0), 1.01);
        assert_eq!(zoom_step_from_percent("25"), Some(0.25));
        assert_eq!(zoom_step_from_percent("12,5"), Some(0.125));
        assert_eq!(zoom_step_from_percent("texto"), None);
    }

    #[test]
    fn los_tiradores_del_lienzo_anuncian_su_direccion() {
        use egui::CursorIcon as C;
        assert_eq!(canvas_resize_cursor(true, false), C::ResizeHorizontal);
        assert_eq!(canvas_resize_cursor(false, true), C::ResizeVertical);
        assert_eq!(canvas_resize_cursor(true, true), C::ResizeNwSe);
    }

    #[test]
    fn zoom_por_rueda_lee_cada_evento_una_sola_vez() {
        let wheel = |delta, modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, delta),
            phase: egui::TouchPhase::Move,
            modifiers,
        };
        let ctrl = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let command = egui::Modifiers {
            command: true,
            ..Default::default()
        };

        assert!(zoom_event_direction(&wheel(1.0, ctrl)) > 0.0);
        assert!(zoom_event_direction(&wheel(-1.0, command)) < 0.0);
        assert_eq!(
            zoom_event_direction(&wheel(1.0, egui::Modifiers::default())),
            0.0
        );
        assert!(zoom_event_direction(&egui::Event::Zoom(1.1)) > 0.0);
    }

    fn app() -> (App, egui::Context) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        (App::new(&cc), ctx)
    }

    fn carpeta(nombre: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lienzo-test-{}-{nombre}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn guardar_y_abrir_en_todos_los_formatos() {
        let dir = carpeta("formatos");
        let (mut a, ctx) = app();
        let mut px = vec![Color32::from_rgb(200, 30, 30); 200];
        px[..60].fill(Color32::from_rgb(10, 120, 250));
        a.doc.load(20, 10, px.clone());
        let todas: Vec<&str> = FORMATS.iter().flat_map(|f| f.1).copied().collect();
        for ext in &todas {
            a.doc.load(20, 10, px.clone());
            let p = dir.join(format!("dibujo.{ext}"));
            for _ in 0..2 {
                assert!(a.save_to(&p), "{ext}: {}", a.status);
            }
            a.open_path(&p, &ctx);
            assert_eq!(a.path.as_deref(), Some(p.as_path()), "{ext}: {}", a.status);
            assert_eq!((a.doc.canvas.w, a.doc.canvas.h), (20, 10));
            // Todos conservan los colores exactos menos JPEG, que comprime.
            let margen = if ext.starts_with('j') { 12 } else { 0 };
            for i in [0, 199] {
                let (c, o) = (a.doc.canvas.pixels()[i], px[i]);
                for (c, o) in c.to_array().into_iter().zip(o.to_array()) {
                    assert!(c.abs_diff(o) <= margen, "{ext}: {c} en vez de {o}");
                }
            }
            if margen == 0 {
                assert_eq!(a.doc.canvas.pixels(), px, "{ext}");
            }
        }
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            todas.len(),
            "quedó un temporal"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// La transparencia vuelve igual en los formatos que la tienen, y se compone
    /// sobre blanco en los demás.
    #[test]
    fn la_transparencia_se_guarda_y_se_abre() {
        let dir = carpeta("alfa");
        let (mut a, ctx) = app();
        let mut px = vec![Color32::from_rgb(200, 30, 30); 200];
        px[..60].fill(Color32::TRANSPARENT);
        for ext in FORMATS.iter().flat_map(|f| f.1) {
            a.doc.load(20, 10, px.clone());
            let p = dir.join(format!("dibujo.{ext}"));
            assert!(a.save_to(&p), "{ext}: {}", a.status);
            a.open_path(&p, &ctx);
            let hueco = a.doc.canvas.flatten()[0];
            if ["png", "webp", "gif", "tif", "tiff", "ico", "tga"].contains(ext) {
                assert_eq!(a.doc.canvas.flatten(), px, "{ext}");
            } else {
                assert!(hueco.a() == 255 && hueco.r() > 243, "{ext}: {hueco:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn las_capas_se_guardan_y_se_abren() {
        let dir = carpeta("capas");
        let (mut a, ctx) = app();
        a.new_layer(false);
        a.doc.canvas.set_layer(1, "cielo".into(), true, 70);
        // Lo que todavía flota también va.
        a.doc.paste(2, 2, vec![Color32::RED; 4]);
        let capas = a.doc.settled_layers();
        assert_eq!(capas[1].px[0], Color32::RED);
        assert!(a.doc.sel.is_some(), "soltó la selección");

        let p = dir.join("a.lienzo");
        assert!(a.save_to(&p), "{}", a.status);
        a.doc.load(1, 1, vec![Color32::WHITE]);
        a.open_path(&p, &ctx);
        assert_eq!(a.doc.canvas.layers_copy(), capas);
        assert!(!a.has_unsaved_changes());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn soltar_un_archivo_lo_abre_y_pregunta_si_hay_cambios() {
        #[derive(Debug)]
        struct Soltado(std::path::PathBuf);
        impl egui::DroppedFile for Soltado {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                unreachable!()
            }
        }
        let dir = carpeta("soltar");
        let p = dir.join("x.png");
        let (mut a, ctx) = app();
        a.doc.load(5, 4, vec![Color32::RED; 20]);
        assert!(a.save_to(&p));
        for cambios in [false, true] {
            a.doc.load(1, 1, vec![Color32::WHITE]);
            a.path = None;
            a.doc.canvas.dirty_file = cambios;
            let input = egui::RawInput {
                max_texture_side: Some(16384),
                dropped_files: vec![std::sync::Arc::new(Soltado(p.clone()))],
                ..Default::default()
            };
            let mut f = eframe::Frame::_new_kittest();
            let mut out = ctx.run_ui(input, |ui| eframe::App::ui(&mut a, ui, &mut f));
            out.textures_delta.clear();
            assert_eq!(a.pending_action.is_some(), cambios);
            assert_eq!(a.path.is_some(), !cambios, "{}", a.status);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_se_pinta_en_una_capa_oculta() {
        let (mut a, ctx) = app();
        a.show_layers = true;
        a.doc.canvas.set_layer(0, String::new(), false, 100);
        frame(&mut a, &ctx, vec![]);
        frame(&mut a, &ctx, vec![]);
        let pos = a.canvas_rect.min + vec2(30.0, 30.0);
        let clic = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let rev = a.doc.canvas.rev;
        frame(&mut a, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(&mut a, &ctx, vec![clic(true)]);
        frame(&mut a, &ctx, vec![clic(false)]);
        assert_eq!(a.doc.canvas.rev, rev);
        assert_eq!(a.status, lang::t("La capa está oculta"));
    }

    #[test]
    fn un_nombre_sin_extension_se_guarda_como_png() {
        let dir = carpeta("nombre");
        for (pedido, queda) in [
            ("foto", "foto.png"),
            ("foto.v2", "foto.v2.png"),
            ("foto.JPG", "foto.JPG"),
            ("foto.webp", "foto.webp"),
            ("foto.lienzo", "foto.lienzo"),
        ] {
            assert_eq!(with_extension(dir.join(pedido)), dir.join(queda));
        }
        // Nadie preguntó si se podía pisar `foto.png`.
        std::fs::write(dir.join("foto.png"), b"original").unwrap();
        assert_eq!(with_extension(dir.join("foto")), dir.join("foto"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn un_guardado_fallido_no_toca_el_archivo() {
        let dir = carpeta("fallo");
        let p = dir.join("icono.ico");
        std::fs::write(&p, b"original").unwrap();
        let (mut a, _) = app(); // 1152 px no entran en un ICO
        a.doc.canvas.dirty_file = true;
        assert!(!a.save_to(&p));
        assert!(a.doc.canvas.dirty_file, "lo dio por guardado");
        assert_eq!(std::fs::read(&p).unwrap(), b"original");

        let p = dir.join("protegido.png");
        std::fs::write(&p, b"original").unwrap();
        let mut permisos = std::fs::metadata(&p).unwrap().permissions();
        let normales = permisos.clone();
        permisos.set_readonly(true);
        std::fs::set_permissions(&p, permisos).unwrap();
        assert!(!a.save_to(&p));
        assert_eq!(std::fs::read(&p).unwrap(), b"original");
        std::fs::set_permissions(&p, normales).unwrap();

        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "quedó un temporal"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn abrir_respeta_la_orientacion_y_el_tamano_maximo() {
        use image::ImageEncoder;
        let dir = carpeta("abrir");
        let p = dir.join("foto.jpg");
        let mut bytes = Vec::new();
        let mut e = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        // Un TIFF mínimo con una sola entrada: Orientation (0x112) = 6.
        e.set_exif_metadata(vec![
            0x49, 0x49, 0x2a, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0,
            0,
        ])
        .unwrap();
        e.write_image(&[9; 40 * 20 * 3], 40, 20, image::ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::write(&p, bytes).unwrap();

        let (w, h, _) = read_image(&p, 40).unwrap();
        assert_eq!((w, h), (20, 40));
        assert!(read_image(&p, 39).is_err(), "no comprobó el tamaño");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retroceso_en_un_campo_no_borra_la_seleccion() {
        let (mut a, ctx) = app();
        let mut valor = 100.0;
        let mut frame = |ctx: &egui::Context, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut cmds = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                cmds = a.keyboard(ui.ctx());
                ui.push_id("campo", |ui| {
                    let r = ui.add(egui::DragValue::new(&mut valor));
                    r.request_focus();
                });
            });
            output.textures_delta.clear();
            cmds
        };
        let retroceso = egui::Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        // Sin foco, la tecla es del lienzo; con foco, del campo.
        assert!(frame(&ctx, vec![retroceso.clone()]).contains(&Cmd::Delete));
        frame(&ctx, vec![]);
        assert!(frame(&ctx, vec![retroceso]).is_empty());
    }

    /// Un frame de la aplicación completa, sin ventana ni GPU.
    fn frame(a: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 860.0))),
            max_texture_side: Some(16384),
            events,
            ..Default::default()
        };
        let mut eframe_frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| {
            eframe::App::ui(a, ui, &mut eframe_frame);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn todos_los_temas_dibujan_y_abren_sus_dialogos() {
        let (mut a, ctx) = app();
        for tema in 0..a.themes.len() {
            a.apply(Cmd::SetTheme(tema), &ctx);
            a.doc.load(800, 500, vec![Color32::WHITE; 800 * 500]);
            frame(&mut a, &ctx, vec![]);
            for i in 0..a.dialogs.popups().len() {
                a.dialogs.close_all();
                *a.dialogs.popups()[i] = true;
                frame(&mut a, &ctx, vec![]);
            }
            a.dialogs.close_all();
            frame(&mut a, &ctx, vec![]);

            // Un trazo de punta a punta, con el puntero de verdad.
            a.status = "un error".into();
            a.doc.set_tool(Tool::Pencil);
            let boton = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let inicio = a.canvas_rect.min + vec2(450.0, 250.0);
            let fin = inicio + vec2(40.0, 0.0);
            frame(&mut a, &ctx, vec![egui::Event::PointerMoved(inicio)]);
            frame(&mut a, &ctx, vec![boton(inicio, true)]);
            frame(&mut a, &ctx, vec![egui::Event::PointerMoved(fin)]);
            frame(&mut a, &ctx, vec![boton(fin, false)]);
            let nombre = &a.theme().name;
            assert_eq!(a.doc.canvas.undo_len(), 1, "{nombre}: no dibujó");
            assert_eq!(a.status, "un error", "{nombre}: el puntero tapó el mensaje");
            assert!(a.position.ends_with("px"));
        }
    }

    #[test]
    fn el_tirador_redondo_gira_la_seleccion_con_el_mouse() {
        let (mut a, ctx) = app();
        a.zoom = 1.0;
        a.doc.paste(100, 60, vec![Color32::RED; 6000]);
        a.doc.sel.as_mut().unwrap().r.x = 300;
        a.doc.sel.as_mut().unwrap().r.y = 200;
        frame(&mut a, &ctx, vec![]);
        let h = a.doc.rotate_handle(GRAB).unwrap();
        let min = a.canvas_rect.min;
        let boton = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        // De arriba del centro (350, 230) a su derecha: un cuarto de vuelta.
        let (inicio, fin) = (min + vec2(h.0, h.1), min + vec2(420.0, 230.0));
        frame(&mut a, &ctx, vec![egui::Event::PointerMoved(inicio)]);
        frame(&mut a, &ctx, vec![boton(inicio, true)]);
        frame(&mut a, &ctx, vec![egui::Event::PointerMoved(fin)]);
        assert_eq!(a.position, "90°");
        frame(&mut a, &ctx, vec![boton(fin, false)]);
        assert!(a.doc.turning().is_none());
        let sel = a.doc.sel.as_ref().unwrap();
        assert!((sel.angle.to_degrees() - 90.0).abs() < 0.1);
    }

    #[test]
    fn pegar_cae_en_la_parte_visible() {
        let (mut a, ctx) = app();
        a.doc.load(1000, 800, vec![Color32::WHITE; 800_000]);
        a.zoom = 2.0;
        frame(&mut a, &ctx, vec![]);
        let mut pegar = |oculto, w: usize, h: usize| {
            a.canvas_rect.min = a.canvas_view_rect.min - oculto;
            a.paste(w, h, vec![Color32::RED; w * h], &ctx);
            let r = &a.doc.sel.as_ref().unwrap().r;
            (r.x, r.y)
        };
        // Sin desplazar, la esquina de siempre.
        assert_eq!(pegar(vec2(-6.0, -6.0), 40, 30), (0, 0));
        // 400 y 200 px de pantalla tapados, más el lugar de los tiradores.
        assert_eq!(pegar(vec2(400.0, 200.0), 40, 30), (217, 117));
        // Cerca del borde se corre para entrar entero.
        assert_eq!(pegar(vec2(1900.0, 1500.0), 100, 90), (900, 710));
        // Más grande que el lienzo: lo agranda y empieza en cero.
        assert_eq!(pegar(vec2(400.0, 200.0), 1200, 900), (0, 0));
    }

    #[test]
    fn lo_copiado_en_lienzo_se_pega_igual_y_al_lado() {
        let (mut a, ctx) = app();
        a.doc.load(1000, 800, vec![Color32::WHITE; 800_000]);
        a.zoom = 2.0;
        frame(&mut a, &ctx, vec![]);
        a.canvas_rect.min = a.canvas_view_rect.min;
        let mut copiar_en = |x, y| {
            a.doc.paste(40, 30, vec![Color32::RED; 1200]);
            let r = &mut a.doc.sel.as_mut().unwrap().r;
            (r.x, r.y) = (x, y);
            a.doc.copy_selection();
            let (w, h, px) = a.doc.clipboard.clone().unwrap();
            [(); 2].map(|_| {
                a.paste(w, h, px.clone(), &ctx);
                let sel = a.doc.sel.as_ref().unwrap();
                assert_eq!((sel.r.w, sel.r.h), (40, 30));
                assert_eq!(sel.pixels().unwrap(), px);
                (sel.r.x, sel.r.y)
            })
        };
        // 16 px de pantalla son 8 del dibujo a 200 %; la segunda vez, otro paso.
        assert_eq!(copiar_en(100, 60), [(108, 68), (116, 76)]);
        // Contra el borde de arriba sigue entrando.
        assert_eq!(copiar_en(0, 0)[0], (8, 8));
        // Si el original quedó lejos de lo que se ve, va a la parte visible.
        assert_eq!(copiar_en(960, 770)[0], (0, 0));
        // Contra la otra esquina se corre para adentro.
        a.canvas_rect.min -= vec2(1500.0, 1300.0);
        let mut max = (960, 770);
        a.doc.clipboard_at = max;
        max = a.beside_original(40, 30, max).unwrap();
        assert_eq!(max, (952, 762));
    }

    #[test]
    fn un_sesgo_desmedido_se_rechaza() {
        let (mut a, ctx) = app();
        frame(&mut a, &ctx, vec![]);
        let (w, h) = canvas::skewed_size(DEFAULT_W, DEFAULT_H, 89.0, 0.0);
        assert!(!a.check_size(w, h, &ctx));
        assert!(!a.status.is_empty());
        a.paste(20_000, 1, vec![Color32::RED; 20_000], &ctx);
        assert_eq!(a.doc.canvas.w, DEFAULT_W);
    }

    #[test]
    fn nuevo_conserva_los_colores() {
        let (mut a, ctx) = app();
        a.doc.color1 = Color32::RED;
        a.apply(Cmd::NewSized(30, 20), &ctx);
        assert_eq!((a.doc.canvas.w, a.doc.canvas.h), (30, 20));
        assert_eq!(a.doc.color1, Color32::RED);
        assert!(!a.has_unsaved_changes());
    }
}
