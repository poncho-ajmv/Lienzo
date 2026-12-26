//! El documento y la lógica de las herramientas.
//!
//! Capa pura: opera sobre `Canvas` y no sabe que existe egui. Recibe eventos ya
//! traducidos a coordenadas del lienzo (`down` / `drag` / `up`), así que se
//! puede testear sin ventana.

use crate::canvas::{invert, Canvas, Layer, Rect};
use crate::shapes::{self, Brush, Pt, Rng, Shape};
use ecolor::Color32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pencil,
    Fill,
    Text,
    Eraser,
    Picker,
    Magnifier,
    Brush,
    Shape,
    Select,
}

impl Tool {
    /// El nombre que ve el usuario, ya traducido.
    ///
    /// La traducción va **acá adentro** y no en cada sitio que lo dibuja: son
    /// trece llamadas repartidas en dos archivos, y con envolverlas una por una
    /// la que se agregue mañana se olvida. `lang` es una tabla de texto de la
    /// biblioteca estándar, así que el motor sigue sin saber que egui existe.
    pub fn label(self) -> &'static str {
        crate::lang::t(match self {
            Self::Pencil => "Lápiz",
            Self::Fill => "Relleno con color",
            Self::Text => "Texto",
            Self::Eraser => "Borrador",
            Self::Picker => "Selector de color",
            Self::Magnifier => "Lupa",
            Self::Brush => "Pinceles",
            Self::Shape => "Formas",
            Self::Select => "Seleccionar",
        })
    }
}

/// Estilo de contorno y de relleno de las formas. Paint ofrece los mismos siete
/// en los dos menús, salvo la primera entrada.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stroke {
    None,
    Solid,
    Crayon,
    Marker,
    Oil,
    NaturalPencil,
    Watercolor,
}

pub const ALL_STROKES: [Stroke; 7] = [
    Stroke::None,
    Stroke::Solid,
    Stroke::Crayon,
    Stroke::Marker,
    Stroke::Oil,
    Stroke::NaturalPencil,
    Stroke::Watercolor,
];

impl Stroke {
    pub fn outline_label(self) -> &'static str {
        crate::lang::t(match self {
            Self::None => "Sin contorno",
            Self::Solid => "Color sólido",
            Self::Crayon => "Crayón",
            Self::Marker => "Marcador",
            Self::Oil => "Óleo",
            Self::NaturalPencil => "Lápiz natural",
            Self::Watercolor => "Acuarela",
        })
    }

    pub fn fill_label(self) -> &'static str {
        match self {
            Self::None => crate::lang::t("Sin relleno"),
            other => other.outline_label(),
        }
    }

    /// Con qué pincel se dibuja este estilo. `None` para los que no son
    /// texturados. Estaba enterrado adentro de `stroke_pts`; sacarlo permite
    /// que la galería previsualice cada estilo con el motor de verdad.
    pub fn brush(self) -> Option<Brush> {
        match self {
            Self::Crayon => Some(Brush::Crayon),
            Self::Marker => Some(Brush::Marker),
            Self::Oil => Some(Brush::Oil),
            Self::NaturalPencil => Some(Brush::NaturalPencil),
            Self::Watercolor => Some(Brush::Watercolor),
            Self::None | Self::Solid => None,
        }
    }

    /// Opacidad con la que se aplica. Los estilos texturados son translúcidos.
    fn alpha(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Solid => 1.0,
            Self::Oil => 0.85,
            Self::Crayon => 0.55,
            Self::Marker => 0.35,
            Self::NaturalPencil => 0.40,
            Self::Watercolor => 0.30,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectMode {
    Rectangular,
    FreeForm,
}

/// Una selección. `px` presente significa que está *levantada* (flotando): los
/// píxeles ya se sacaron del lienzo y se mueven con ella.
pub struct Selection {
    /// La caja **sin girar**.
    pub r: Area,
    /// El giro alrededor del centro, en radianes y en el sentido del reloj. Los
    /// píxeles no se tocan hasta bajarla: girar diez veces no los degrada.
    pub angle: f32,
    pub px: Option<Vec<Color32>>,
    /// Máscara de forma libre, en coordenadas del lienzo. `None` = rectangular.
    pub lasso: Option<Vec<Pt>>,
    /// El tamaño con el que se levantaron los píxeles.
    ///
    /// `r` cambia al estirar la selección; `px` **no**. Se remuestrea al leerlo
    /// y siempre desde el original, porque reescalar sobre lo ya reescalado
    /// pierde detalle en cada tirón: agrandar y volver a achicar dejaría un
    /// borrón en vez de la imagen de antes.
    pub src: (usize, usize),
}

/// Como `Rect`, pero puede empezar fuera del lienzo: la caja sin girar de algo
/// girado contra un borde cae afuera aunque lo girado esté adentro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
}

impl From<Rect> for Area {
    fn from(r: Rect) -> Self {
        Self {
            x: r.x as i32,
            y: r.y as i32,
            w: r.w,
            h: r.h,
        }
    }
}

impl Area {
    fn center(self) -> Pt {
        (
            self.x as f32 + self.w as f32 / 2.0,
            self.y as f32 + self.h as f32 / 2.0,
        )
    }

    /// La parte que cae dentro del lienzo.
    fn clip(self, canvas: &Canvas) -> Option<Rect> {
        let (x, y) = (self.x.max(0), self.y.max(0));
        let w = (self.x + self.w as i32).min(canvas.w as i32) - x;
        let h = (self.y + self.h as i32).min(canvas.h as i32) - y;
        (w > 0 && h > 0).then(|| Rect::new(x as usize, y as usize, w as usize, h as usize))
    }
}

impl Selection {
    /// Baja lo que flota, con el tamaño y el giro puestos: la parte que cae en
    /// el lienzo.
    fn stamp(&self, canvas: &mut Canvas, key: Option<Color32>) {
        if let Some(r) = self.bounds().clip(canvas) {
            if let Some(px) = self.render(r.into()) {
                canvas.put_region(r, &px, key);
            }
        }
    }

    /// Pinta de `bg` sólo lo seleccionado: con un lazo, no toda su caja.
    fn clear(&self, canvas: &mut Canvas, bg: Color32) {
        let Some(poly) = &self.lasso else {
            if let Some(r) = self.r.clip(canvas) {
                canvas.clear_region(r, bg);
            }
            return;
        };
        let Some(r) = self.r.clip(canvas) else { return };
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                if in_lasso(x, y, poly) {
                    canvas.set(x as i32, y as i32, bg);
                }
            }
        }
    }

    /// Los píxeles al tamaño que tiene `r` ahora, sin girar.
    pub fn pixels(&self) -> Option<Vec<Color32>> {
        let px = self.px.as_ref()?;
        if (self.r.w, self.r.h) == self.src {
            return Some(px.clone());
        }
        let (sw, sh) = self.src;
        if sw == 0 || sh == 0 {
            return Some(px.clone());
        }
        // Vecino más cercano, igual que `Canvas::scale`: en un editor de píxeles
        // interpolar sería mentir sobre lo que hay.
        let mut out = Vec::with_capacity(self.r.w * self.r.h);
        for y in 0..self.r.h {
            let sy = y * sh / self.r.h;
            for x in 0..self.r.w {
                let sx = x * sw / self.r.w;
                out.push(px[sy * sw + sx]);
            }
        }
        Some(out)
    }

    fn flip_pixels(&mut self, horizontal: bool) -> bool {
        let Some(px) = self.px.as_mut() else {
            return false;
        };
        // El contorno del lazo se refleja con sus píxeles.
        if let Some(poly) = &mut self.lasso {
            let axis = |p: &Pt| if horizontal { p.0 } else { p.1 };
            let min = poly.iter().map(axis).fold(f32::MAX, f32::min);
            let max = poly.iter().map(axis).fold(f32::MIN, f32::max);
            for p in poly {
                let v = if horizontal { &mut p.0 } else { &mut p.1 };
                *v = min + max - *v;
            }
        }
        let (w, h) = self.src;
        if horizontal {
            for row in px.chunks_exact_mut(w) {
                row.reverse();
            }
        } else {
            for y in 0..h / 2 {
                for x in 0..w {
                    px.swap(y * w + x, (h - 1 - y) * w + x);
                }
            }
        }
        true
    }

    /// Dónde está la manija `i`, en coordenadas del lienzo.
    pub fn handle(&self, i: usize) -> Pt {
        self.place(SEL_HANDLES[i])
    }

    /// Un punto de la caja (0..=1 en cada eje), ya girado.
    pub fn place(&self, (hx, hy): Pt) -> Pt {
        let p = (
            self.r.x as f32 + hx * self.r.w as f32,
            self.r.y as f32 + hy * self.r.h as f32,
        );
        turn(p, self.r.center(), self.angle)
    }

    pub fn contains(&self, p: Pt) -> bool {
        let (x, y) = turn(p, self.r.center(), -self.angle);
        let (x, y) = (x - self.r.x as f32, y - self.r.y as f32);
        x >= 0.0 && y >= 0.0 && x < self.r.w as f32 && y < self.r.h as f32
    }

    /// La caja recta que ocupa en el lienzo con el giro puesto.
    fn bounds(&self) -> Area {
        if self.angle == 0.0 {
            return self.r;
        }
        let c = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|h| self.place(h));
        // El margen absorbe el error de redondeo de un giro de 90° justos.
        let lo = |v: [f32; 4]| (v.into_iter().fold(f32::MAX, f32::min) + 0.01).floor() as i32;
        let hi = |v: [f32; 4]| (v.into_iter().fold(f32::MIN, f32::max) - 0.01).ceil() as i32;
        let (xs, ys) = (c.map(|p| p.0), c.map(|p| p.1));
        let (x, y) = (lo(xs), lo(ys));
        Area {
            x,
            y,
            w: (hi(xs) - x).max(1) as usize,
            h: (hi(ys) - y).max(1) as usize,
        }
    }

    /// Los píxeles de `area` con el tamaño y el giro puestos. Lo que cae fuera
    /// de la selección sale `TRANSPARENT`.
    fn render(&self, area: Area) -> Option<Vec<Color32>> {
        let px = self.px.as_ref()?;
        let (sw, sh) = self.src;
        let (sin, cos) = (-self.angle).sin_cos();
        let (cx, cy) = self.r.center();
        let mut out = Vec::with_capacity(area.w * area.h);
        for y in 0..area.h {
            // El centro del píxel, corrido un pelo: en un giro de 90° puede caer
            // justo en un borde, y así el desempate es siempre el mismo.
            let dy = (area.y + y as i32) as f32 + 0.501 - cy;
            for x in 0..area.w {
                let dx = (area.x + x as i32) as f32 + 0.501 - cx;
                let lx = (dx * cos - dy * sin + self.r.w as f32 / 2.0).floor();
                let ly = (dx * sin + dy * cos + self.r.h as f32 / 2.0).floor();
                let inside = lx >= 0.0 && ly >= 0.0 && lx < self.r.w as f32 && ly < self.r.h as f32;
                out.push(if inside {
                    px[ly as usize * sh / self.r.h * sw + lx as usize * sw / self.r.w]
                } else {
                    Color32::TRANSPARENT
                });
            }
        }
        Some(out)
    }
}

/// Las ocho manijas en coordenadas de la caja: 0 es un borde y 1 el opuesto.
/// Con 0.5 ese eje no se mueve, así que estirar es una sola cuenta para las
/// ocho en vez de ocho casos distintos.
pub const SEL_HANDLES: [(f32, f32); 8] = [
    (0.0, 0.0),
    (0.5, 0.0),
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (0.0, 0.5),
];

/// Lo que está pasando con el puntero en este momento.
enum Drag {
    None,
    Freehand {
        last: Pt,
    },
    Shape {
        a: Pt,
        b: Pt,
    },
    /// La curva de Paint: primero el segmento, después dos tirones.
    Curve {
        a: Pt,
        b: Pt,
        ctrl: Option<Pt>,
    },
    Polygon {
        pts: Vec<Pt>,
    },
    SelectNew {
        a: Pt,
        lasso: Vec<Pt>,
    },
    SelectMove {
        grab: Pt,
        origin: (i32, i32),
    },
    /// Estirando la selección por una manija. `orig` es la caja de antes de
    /// empezar: sin ella cada frame estiraría sobre lo estirado y el tirón se
    /// aceleraría solo.
    SelectScale {
        handle: usize,
        orig: Area,
        flip_x: bool,
        flip_y: bool,
    },
    /// Girando la selección: el ángulo del puntero y el de la selección al
    /// empezar, y de qué lado del borde estaba el tirador.
    SelectRotate {
        grab: f32,
        start: f32,
        side: f32,
    },
}

pub struct Doc {
    pub canvas: Canvas,
    pub tool: Tool,
    pub brush: Brush,
    pub shape: Shape,
    pub outline: Stroke,
    pub fill_style: Stroke,
    pub select_mode: SelectMode,
    /// Toggle global de Paint, no propiedad de cada selección.
    pub transparent_selection: bool,
    pub width: f32,
    pub color1: Color32,
    pub color2: Color32,
    pub sel: Option<Selection>,
    pub clipboard: Option<(usize, usize, Vec<Color32>)>,
    /// De dónde salió `clipboard`, para pegarlo al lado.
    pub clipboard_at: (i32, i32),
    /// true mientras se dibuja con el botón derecho: invierte los colores.
    swap: bool,
    drag: Drag,
    rng: Rng,
}

impl Doc {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            canvas: Canvas::new(w, h),
            tool: Tool::Pencil,
            brush: Brush::Round,
            shape: Shape::Line,
            outline: Stroke::Solid,
            fill_style: Stroke::None,
            select_mode: SelectMode::Rectangular,
            transparent_selection: false,
            width: 1.0,
            color1: Color32::BLACK,
            color2: Color32::WHITE,
            sel: None,
            clipboard: None,
            clipboard_at: (0, 0),
            swap: false,
            drag: Drag::None,
            rng: Rng::new(),
        }
    }

    /// Reemplaza el bitmap y cancela cualquier interacción del documento viejo.
    pub fn load(&mut self, w: usize, h: usize, px: Vec<Color32>) {
        self.sel = None;
        self.drag = Drag::None;
        self.swap = false;
        self.canvas.load(w, h, px);
    }

    /// Color de trazo, ya considerando si se está usando el botón derecho.
    pub fn fg(&self) -> Color32 {
        if self.swap {
            self.color2
        } else {
            self.color1
        }
    }

    /// El otro color. Es con el que borra el borrador y con el que se rellena
    /// el hueco al mover una selección.
    pub fn bg(&self) -> Color32 {
        if self.swap {
            self.color1
        } else {
            self.color2
        }
    }

    pub fn set_tool(&mut self, t: Tool) {
        if self.tool != t {
            // Sin esto, una curva o un polígono a medio hacer queda armado: el
            // primer clic de la herramienta nueva lo consume `continue_multistep`
            // y además deja abierto el `begin_stroke` que nadie cierra.
            self.settle();
            self.tool = t;
        }
    }

    /// Termina lo que esté a medias —polígono, trazo o selección— para que el
    /// lienzo y el historial queden coherentes. Va antes de toda operación que
    /// no venga del puntero.
    pub fn settle(&mut self) {
        self.finish_multistep();
        self.drag = Drag::None;
        self.commit_selection();
        self.canvas.end_stroke();
    }

    pub fn undo(&mut self) {
        // Un polígono a medio hacer todavía no pintó nada: deshacer es soltarlo.
        if self.is_multistep_active() {
            self.drag = Drag::None;
            self.canvas.restart_stroke();
            self.canvas.end_stroke();
            return;
        }
        self.settle();
        self.canvas.undo();
    }

    pub fn redo(&mut self) {
        self.settle();
        self.canvas.redo();
    }

    // ------------------------------------------------------------ selección

    pub fn select_all(&mut self) {
        self.settle();
        self.tool = Tool::Select;
        self.sel = Some(Selection {
            r: Rect::new(0, 0, self.canvas.w, self.canvas.h).into(),
            angle: 0.0,
            px: None,
            lasso: None,
            src: (self.canvas.w, self.canvas.h),
        });
    }

    /// Saca los píxeles de la selección del lienzo y los deja flotando.
    fn lift(&mut self) {
        let bg = self.canvas.hole(self.bg());
        let Some(sel) = &mut self.sel else { return };
        // Ya levantada, el trazo que abrió la primera vez sigue vivo: abrir otro
        // guardaría el hueco como un paso aparte.
        if sel.px.is_some() {
            return;
        }
        self.canvas.begin_stroke();
        sel.px = Some(selected_pixels(&self.canvas, sel));
        sel.src = (sel.r.w, sel.r.h);
        sel.clear(&mut self.canvas, bg);
    }

    /// Baja la selección flotante al lienzo. Es idempotente.
    pub fn commit_selection(&mut self) {
        let Some(sel) = self.sel.take() else { return };
        if sel.px.is_none() {
            return;
        }
        // Si mover la selección ya dejó un trazo abierto, se reusa.
        if !self.canvas.stroke_open() {
            self.canvas.begin_stroke();
        }
        let key = self.selection_key();
        sel.stamp(&mut self.canvas, key);
        self.canvas.end_stroke();
    }

    fn selection_key(&self) -> Option<Color32> {
        self.transparent_selection.then_some(self.color2)
    }

    /// Las capas como quedarían al soltar la selección, sin soltarla.
    pub fn settled_layers(&self) -> Vec<Layer> {
        let all = self.canvas.layers_copy();
        let Some(sel) = &self.sel else { return all };
        let mut c = Canvas::new(1, 1);
        c.load_layers(self.canvas.w, self.canvas.h, all, self.canvas.active());
        sel.stamp(&mut c, self.selection_key());
        c.layers_copy()
    }

    pub fn delete_selection(&mut self) {
        let Some(sel) = self.sel.take() else { return };
        // Si está flotando, el hueco ya se pintó al levantarla.
        if sel.px.is_none() {
            self.canvas.begin_stroke();
            let hole = self.canvas.hole(self.color2);
            sel.clear(&mut self.canvas, hole);
        }
        self.canvas.end_stroke();
    }

    pub fn copy_selection(&mut self) {
        let Some(sel) = &self.sel else { return };
        let area = sel.bounds();
        let px = sel
            .render(area)
            .unwrap_or_else(|| selected_pixels(&self.canvas, sel));
        self.clipboard = Some((area.w, area.h, px));
        self.clipboard_at = (area.x, area.y);
    }

    pub fn cut_selection(&mut self) {
        self.copy_selection();
        self.delete_selection();
    }

    /// Pega una selección flotante desde (0,0). Como Paint, el lienzo sólo
    /// crece: una imagen pequeña no reduce el trabajo existente.
    pub fn paste(&mut self, w: usize, h: usize, px: Vec<Color32>) {
        if w == 0 || h == 0 || px.len() != w * h {
            return;
        }
        self.settle();
        self.tool = Tool::Select;
        // Lo pegado todavía flota, pero cerrar sin preguntar lo perdería.
        self.canvas.touch();
        self.canvas
            .resize_canvas(self.canvas.w.max(w), self.canvas.h.max(h), self.bg());
        self.sel = Some(Selection {
            r: Rect::new(0, 0, w, h).into(),
            angle: 0.0,
            px: Some(px),
            lasso: None,
            src: (w, h),
        });
    }

    fn flip_selection(&mut self, horizontal: bool) -> bool {
        self.lift();
        let Some(sel) = self.sel.as_mut() else {
            return false;
        };
        // El espejo de algo girado gira para el otro lado.
        sel.angle = -sel.angle;
        sel.flip_pixels(horizontal)
    }

    /// Dónde está el tirador redondo para girar: arriba de la selección, o
    /// adentro si arriba se sale del lienzo. `grab` es el mismo de `down`.
    pub fn rotate_handle(&self, grab: f32) -> Option<Pt> {
        self.rotate_grip(grab).map(|(p, _)| p)
    }

    fn rotate_grip(&self, grab: f32) -> Option<(Pt, f32)> {
        let sel = self.sel.as_ref()?;
        let at = |side: f32| {
            let top = (sel.r.center().0, sel.r.y as f32 + side * grab * 3.5);
            turn(top, sel.r.center(), sel.angle)
        };
        let side = match self.drag {
            Drag::SelectRotate { side, .. } => side,
            _ => {
                let (x, y) = at(-1.0);
                let inside =
                    x >= 0.0 && y >= 0.0 && x < self.canvas.w as f32 && y < self.canvas.h as f32;
                if inside {
                    -1.0
                } else {
                    1.0
                }
            }
        };
        Some((at(side), side))
    }

    /// Los grados de la selección mientras se la está girando.
    pub fn turning(&self) -> Option<f32> {
        match (&self.drag, &self.sel) {
            (Drag::SelectRotate { .. }, Some(s)) => Some(s.angle.to_degrees()),
            _ => None,
        }
    }

    pub fn flip_horizontal(&mut self) {
        if !self.flip_selection(true) {
            self.settle();
            self.canvas.flip_horizontal();
        }
    }

    pub fn flip_vertical(&mut self) {
        if !self.flip_selection(false) {
            self.settle();
            self.canvas.flip_vertical();
        }
    }

    pub fn invert_selection_colors(&mut self) {
        self.lift();
        if let Some(px) = self.sel.as_mut().and_then(|s| s.px.as_mut()) {
            for c in px.iter_mut().filter(|c| **c != Color32::TRANSPARENT) {
                *c = invert(*c);
            }
            self.commit_selection();
            return;
        }
        self.settle();
        self.canvas.begin_stroke();
        self.canvas
            .invert_region(Rect::new(0, 0, self.canvas.w, self.canvas.h));
        self.canvas.end_stroke();
    }

    pub fn crop_to_selection(&mut self) {
        let Some(r) = self.sel.as_ref().map(Selection::bounds) else {
            return;
        };
        // Primero baja la selección: si está flotando, el lienzo tiene el hueco
        // y recortaríamos un rectángulo vacío.
        self.commit_selection();
        // Y recorta el rectángulo al lienzo: al mover o pegar puede haberse ido
        // afuera, y `region` indexa sin red.
        let Some(r) = r.clip(&self.canvas) else {
            return;
        };
        self.canvas.crop(r);
    }

    // --------------------------------------------------------- interacción

    /// `right` es true si se está usando el botón derecho.
    /// `grab` es el radio de agarre de las manijas **en píxeles del lienzo**.
    /// Se pasa desde afuera porque depende del zoom, y el documento no lo sabe.
    pub fn down(&mut self, p: Pt, right: bool, grab: f32) {
        self.swap = right;
        let ip = (p.0.round() as i32, p.1.round() as i32);

        // La curva y el polígono se dibujan en varios pasos, así que un clic
        // nuevo continúa el trazo en vez de empezar otro.
        if let Drag::Curve { .. } | Drag::Polygon { .. } = self.drag {
            self.continue_multistep(p);
            return;
        }

        match self.tool {
            Tool::Select => {
                if let Some((h, side)) = self.rotate_grip(grab) {
                    if dist(p, h) <= grab {
                        self.lift();
                        if let Some(s) = &self.sel {
                            self.drag = Drag::SelectRotate {
                                grab: heading(s.r.center(), p),
                                start: s.angle,
                                side,
                            };
                        }
                        return;
                    }
                }

                // Se resuelve a un bool antes de seguir: dejar viva la
                // referencia a `self.sel` bloquearía la llamada a `lift`.
                // Las manijas primero: la esquina cae **dentro** de la caja,
                // así que probando el interior antes nunca se llegaría a ellas.
                let manija = self.sel.as_ref().and_then(|s| {
                    (0..8).find(|i| {
                        let h = s.handle(*i);
                        (p.0 - h.0).abs() <= grab && (p.1 - h.1).abs() <= grab
                    })
                });
                if let Some(i) = manija {
                    self.lift();
                    let orig = self
                        .sel
                        .as_ref()
                        .map(|s| s.r)
                        .unwrap_or(Rect::new(0, 0, 1, 1).into());
                    self.drag = Drag::SelectScale {
                        handle: i,
                        orig,
                        flip_x: false,
                        flip_y: false,
                    };
                    return;
                }

                let inside = self.sel.as_ref().is_some_and(|s| s.contains(p));
                if inside {
                    self.lift();
                    let origin = self.sel.as_ref().map(|s| (s.r.x, s.r.y)).unwrap_or((0, 0));
                    self.drag = Drag::SelectMove { grab: p, origin };
                    return;
                }
                self.commit_selection();
                self.drag = Drag::SelectNew {
                    a: p,
                    lasso: vec![p],
                };
            }

            Tool::Picker => {
                if let Some(c) = self.canvas.visible_color(ip.0, ip.1) {
                    if right {
                        self.color2 = c;
                    } else {
                        self.color1 = c;
                    }
                }
            }

            Tool::Magnifier => {} // el zoom lo maneja la UI

            Tool::Fill => {
                self.commit_selection();
                self.canvas.begin_stroke();
                self.canvas.fill(ip.0, ip.1, self.fg());
                self.canvas.end_stroke();
            }

            Tool::Text => {} // la UI abre el cuadro de texto

            Tool::Shape => {
                self.commit_selection();
                self.canvas.begin_stroke();
                self.drag = match self.shape {
                    Shape::Curve => Drag::Curve {
                        a: p,
                        b: p,
                        ctrl: None,
                    },
                    Shape::Polygon => Drag::Polygon { pts: vec![p] },
                    _ => Drag::Shape { a: p, b: p },
                };
            }

            Tool::Pencil | Tool::Brush | Tool::Eraser => {
                self.commit_selection();
                self.canvas.begin_stroke();
                self.paint_at(p, p, right);
                self.drag = Drag::Freehand { last: p };
            }
        }
    }

    /// Se saca el estado del arrastre con `mem::replace` antes de tocar nada:
    /// si se lo dejara prestado, ningún brazo podría llamar a un método que
    /// necesite `self` entero.
    pub fn drag_to(&mut self, p: Pt, shift: bool) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None => {}

            Drag::Freehand { last } => {
                let right = self.swap;
                self.paint_at(last, p, right);
                self.drag = Drag::Freehand { last: p };
            }

            Drag::Shape { a, .. } => {
                let b = if shift {
                    constrain(a, p, self.shape)
                } else {
                    p
                };
                let pts = self.shape.points(a.0, a.1, b.0, b.1);
                self.preview_pts(&pts, self.shape.is_closed());
                self.drag = Drag::Shape { a, b };
            }

            Drag::Curve { a, b, ctrl } => {
                let (b, ctrl) = if ctrl.is_none() {
                    (
                        if shift {
                            constrain(a, p, Shape::Line)
                        } else {
                            p
                        },
                        None,
                    )
                } else {
                    (b, Some(p))
                };
                let pts = shapes::quadratic(a, ctrl.unwrap_or(mid(a, b)), b, 48);
                self.preview_pts(&pts, false);
                self.drag = Drag::Curve { a, b, ctrl };
            }

            Drag::Polygon { pts } => {
                let mut v = pts.clone();
                v.push(p);
                // Abierto hasta que se cierre; sin contorno sólo se vería el relleno.
                self.preview_pts(&v, self.outline == Stroke::None);
                self.drag = Drag::Polygon { pts };
            }

            Drag::SelectNew { a, mut lasso } => {
                let free = self.select_mode == SelectMode::FreeForm;
                if free {
                    lasso.push(p);
                }
                let poly = if free { Some(lasso.clone()) } else { None };
                let bounds = if free {
                    lasso_bounds(&lasso, self.canvas.w, self.canvas.h)
                } else {
                    Rect::from_corners(
                        (a.0 as i32, a.1 as i32),
                        (p.0 as i32, p.1 as i32),
                        self.canvas.w,
                        self.canvas.h,
                    )
                };
                if let Some(r) = bounds {
                    self.sel = Some(Selection {
                        r: r.into(),
                        angle: 0.0,
                        px: None,
                        lasso: poly,
                        src: (r.w, r.h),
                    });
                }
                self.drag = Drag::SelectNew { a, lasso };
            }

            Drag::SelectScale {
                handle,
                orig,
                mut flip_x,
                mut flip_y,
            } => {
                if let Some(sel) = self.sel.as_mut() {
                    // Girada, se estira en sus propios ejes.
                    let p = if sel.angle == 0.0 {
                        p
                    } else {
                        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                        let p = (p.0.clamp(0.0, w), p.1.clamp(0.0, h));
                        turn(p, orig.center(), -sel.angle)
                    };
                    let (hx, hy) = SEL_HANDLES[handle];
                    let (mut l, mut t) = (orig.x as f32, orig.y as f32);
                    let (mut r, mut b) = (l + orig.w as f32, t + orig.h as f32);
                    if hx == 0.0 {
                        let crossed = p.0 > r;
                        (l, r) = (p.0.min(r), p.0.max(r));
                        if crossed != flip_x {
                            sel.flip_pixels(true);
                            flip_x = crossed;
                        }
                    } else if hx == 1.0 {
                        let crossed = p.0 < l;
                        (l, r) = (p.0.min(l), p.0.max(l));
                        if crossed != flip_x {
                            sel.flip_pixels(true);
                            flip_x = crossed;
                        }
                    }
                    if hy == 0.0 {
                        let crossed = p.1 > b;
                        (t, b) = (p.1.min(b), p.1.max(b));
                        if crossed != flip_y {
                            sel.flip_pixels(false);
                            flip_y = crossed;
                        }
                    } else if hy == 1.0 {
                        let crossed = p.1 < t;
                        (t, b) = (p.1.min(t), p.1.max(t));
                        if crossed != flip_y {
                            sel.flip_pixels(false);
                            flip_y = crossed;
                        }
                    }
                    if sel.angle == 0.0 {
                        // Se topa contra el lienzo sin correr el lado opuesto.
                        (sel.r.x, sel.r.w) = span(l, r, self.canvas.w);
                        (sel.r.y, sel.r.h) = span(t, b, self.canvas.h);
                    } else {
                        // El centro nuevo se gira con el resto: así el lado
                        // opuesto a la manija se queda quieto.
                        let c = turn(mid((l, t), (r, b)), orig.center(), sel.angle);
                        let (w, h) = ((r - l).round().max(1.0), (b - t).round().max(1.0));
                        sel.r = Area {
                            x: (c.0 - w / 2.0).round() as i32,
                            y: (c.1 - h / 2.0).round() as i32,
                            w: w as usize,
                            h: h as usize,
                        };
                    }
                }
                self.drag = Drag::SelectScale {
                    handle,
                    orig,
                    flip_x,
                    flip_y,
                };
            }

            Drag::SelectMove { grab, origin } => {
                let (dx, dy) = (p.0 - grab.0, p.1 - grab.1);
                // Con tope arriba también: sin él la selección se puede sacar
                // del lienzo sin vuelta, y `region` termina leyendo fuera.
                if let Some(sel) = &mut self.sel {
                    // Lo que se topa es la caja girada, no la original.
                    let b = sel.bounds();
                    let (ox, oy) = (b.x - sel.r.x, b.y - sel.r.y);
                    sel.r.x = slide(origin.0 + ox, dx, b.w, self.canvas.w) - ox;
                    sel.r.y = slide(origin.1 + oy, dy, b.h, self.canvas.h) - oy;
                }
                self.drag = Drag::SelectMove { grab, origin };
            }

            Drag::SelectRotate { grab, start, side } => {
                if let Some(sel) = &mut self.sel {
                    let mut deg = (start + heading(sel.r.center(), p) - grab).to_degrees();
                    if shift {
                        deg = (deg / 15.0).round() * 15.0;
                    }
                    sel.angle = deg.rem_euclid(360.0).to_radians();
                }
                self.drag = Drag::SelectRotate { grab, start, side };
            }
        }
    }

    pub fn up(&mut self, _p: Pt) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Freehand { .. } => {
                self.canvas.end_stroke();
            }

            Drag::Shape { a, b } => {
                let pts = self.shape.points(a.0, a.1, b.0, b.1);
                self.rasterize_pts(&pts, self.shape.is_closed());
                self.canvas.end_stroke();
            }

            // La curva y el polígono siguen vivos tras soltar: se reponen.
            Drag::Curve { a, b, ctrl } => {
                self.drag = Drag::Curve { a, b, ctrl };
            }
            Drag::Polygon { pts } => {
                self.drag = Drag::Polygon { pts };
            }

            Drag::SelectNew { .. } => {
                // Un clic sin arrastre deselecciona.
                if let Some(s) = &self.sel {
                    if s.r.w < 2 || s.r.h < 2 {
                        self.sel = None;
                    }
                }
            }

            // No se cierra acá: el trazo que abrió `down` al levantarla queda
            // abierto y lo cierra `commit_selection`, así el hueco y lo que se
            // baja encima entran en un solo paso del historial.
            Drag::SelectMove { .. } | Drag::SelectScale { .. } | Drag::SelectRotate { .. } => {}
            Drag::None => {}
        }
        self.swap = false;
    }

    /// Continúa una curva o un polígono con un clic más.
    fn continue_multistep(&mut self, p: Pt) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Curve { a, b, ctrl } => {
                if ctrl.is_none() {
                    self.drag = Drag::Curve {
                        a,
                        b,
                        ctrl: Some(p),
                    };
                } else {
                    // Segundo tirón: se confirma.
                    let pts = shapes::quadratic(a, p, b, 48);
                    self.rasterize_pts(&pts, false);
                    self.canvas.end_stroke();
                }
            }
            Drag::Polygon { mut pts } => {
                // Un clic sobre el primer punto cierra el polígono.
                let close = pts.len() > 2 && dist(p, pts[0]) < 8.0;
                if close {
                    let v = pts.clone();
                    self.rasterize_pts(&v, true);
                    self.canvas.end_stroke();
                } else {
                    pts.push(p);
                    self.drag = Drag::Polygon { pts };
                }
            }
            other => self.drag = other,
        }
    }

    /// Cierra una curva o un polígono a medio hacer (doble clic, Enter, Escape).
    pub fn finish_multistep(&mut self) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Curve { a, b, ctrl } => {
                let pts = shapes::quadratic(a, ctrl.unwrap_or(mid(a, b)), b, 48);
                self.rasterize_pts(&pts, false);
                self.canvas.end_stroke();
            }
            Drag::Polygon { pts } => {
                self.canvas.restart_stroke();
                if pts.len() > 2 {
                    self.rasterize_pts(&pts, true);
                }
                self.canvas.end_stroke();
            }
            other => self.drag = other,
        }
    }

    pub fn is_multistep_active(&self) -> bool {
        matches!(self.drag, Drag::Curve { .. } | Drag::Polygon { .. })
    }

    // ------------------------------------------------------------ pintado

    fn paint_at(&mut self, a: Pt, b: Pt, right: bool) {
        let col = self.fg();
        match self.tool {
            Tool::Pencil => {
                // El lápiz de Paint es duro y sin antialiasing: es lo que hace
                // que el balde de relleno funcione sin dejar halos.
                shapes::line(&mut self.canvas, a, b, self.width, col);
            }
            Tool::Brush => {
                let (brush, width) = (self.brush, self.width.max(3.0));
                let mut rng = std::mem::take(&mut self.rng);
                shapes::brush_stroke(&mut self.canvas, brush, a, b, width, col, &mut rng);
                self.rng = rng;
            }
            Tool::Eraser => {
                let w = self.width.max(4.0);
                let r = (w / 2.0).ceil() as i32 + 1;
                let (from, to) = (self.color1, self.canvas.hole(self.color2));
                let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0);
                for i in 0..=steps as i32 {
                    let t = i as f32 / steps;
                    let x = (a.0 + (b.0 - a.0) * t).round() as i32;
                    let y = (a.1 + (b.1 - a.1) * t).round() as i32;
                    if !right {
                        // El nib del borrador es cuadrado, no redondo.
                        shapes::stamp_square(&mut self.canvas, x, y, w, to);
                    } else if let Some(rect) = Rect::from_corners(
                        (x - r, y - r),
                        (x + r, y + r),
                        self.canvas.w,
                        self.canvas.h,
                    ) {
                        // Borrador selectivo: sólo reemplaza el Color 1 por el 2.
                        self.canvas.replace_color_in(rect, from, to);
                    }
                }
            }
            _ => {}
        }
    }

    /// La vista previa es la forma misma: mismo grosor, color, relleno y textura.
    fn preview_pts(&mut self, pts: &[Pt], closed: bool) {
        // El azar se repone para que la textura no titile al arrastrar y salga
        // igual al soltar.
        let rng = self.rng.clone();
        self.rasterize_pts(pts, closed);
        self.rng = rng;
    }

    fn rasterize_pts(&mut self, pts: &[Pt], closed: bool) {
        self.canvas.restart_stroke();
        // El relleno usa el Color 2 y va primero, para que el contorno lo tape.
        if closed && self.fill_style != Stroke::None {
            let a = self.fill_style.alpha();
            let col = self.bg();
            if a >= 1.0 {
                shapes::fill_polygon(&mut self.canvas, pts, col);
            } else {
                // Relleno translúcido: se pinta en un lienzo aparte y se mezcla.
                let mut tmp = Canvas::new(self.canvas.w, self.canvas.h);
                let key = Color32::from_rgb(1, 2, 3); // marca improbable
                tmp.clear_region(Rect::new(0, 0, tmp.w, tmp.h), key);
                shapes::fill_polygon(&mut tmp, pts, col);
                let Some(r) = lasso_bounds(pts, tmp.w, tmp.h) else {
                    return;
                };
                for y in r.y as i32..(r.y + r.h) as i32 {
                    for x in r.x as i32..(r.x + r.w) as i32 {
                        if tmp.geti(x, y) != Some(key) {
                            self.canvas.blend(x, y, col, a);
                        }
                    }
                }
            }
        }
        if self.outline != Stroke::None {
            self.stroke_pts(pts, closed);
        }
    }

    fn stroke_pts(&mut self, pts: &[Pt], closed: bool) {
        if self.outline == Stroke::None {
            return;
        }
        let col = self.fg();
        let w = self.width.max(1.0);
        if self.outline == Stroke::Solid {
            shapes::stroke_polyline(&mut self.canvas, pts, closed, w, col);
            return;
        }
        // Contornos texturados: se recorre con el pincel equivalente.
        let brush = self.outline.brush().unwrap_or(Brush::Watercolor);
        let mut rng = std::mem::take(&mut self.rng);
        let n = pts.len();
        for i in 0..n.saturating_sub(1) {
            shapes::brush_stroke(
                &mut self.canvas,
                brush,
                pts[i],
                pts[i + 1],
                w,
                col,
                &mut rng,
            );
        }
        if closed && n > 1 {
            shapes::brush_stroke(
                &mut self.canvas,
                brush,
                pts[n - 1],
                pts[0],
                w,
                col,
                &mut rng,
            );
        }
        self.rng = rng;
    }
}

fn mid(a: Pt, b: Pt) -> Pt {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

fn dist(a: Pt, b: Pt) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Shift en Paint: círculo o cuadrado perfecto, y líneas a múltiplos de 45°.
fn constrain(a: Pt, b: Pt, shape: Shape) -> Pt {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    if matches!(shape, Shape::Line | Shape::Curve) {
        let ang =
            (dy.atan2(dx) / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4;
        let d = (dx * dx + dy * dy).sqrt();
        (a.0 + ang.cos() * d, a.1 + ang.sin() * d)
    } else {
        let m = dx.abs().max(dy.abs());
        (
            a.0 + m * if dx < 0.0 { -1.0 } else { 1.0 },
            a.1 + m * if dy < 0.0 { -1.0 } else { 1.0 },
        )
    }
}

/// Gira `p` alrededor de `c`, en el sentido del reloj (la Y va hacia abajo).
fn turn(p: Pt, c: Pt, angle: f32) -> Pt {
    let (sin, cos) = angle.sin_cos();
    let (dx, dy) = (p.0 - c.0, p.1 - c.1);
    (c.0 + dx * cos - dy * sin, c.1 + dx * sin + dy * cos)
}

/// Hacia dónde cae `p` visto desde `c`, en radianes.
fn heading(c: Pt, p: Pt) -> f32 {
    (p.1 - c.1).atan2(p.0 - c.0)
}

/// Corre `d` píxeles un tramo de largo `len` sin sacarlo de `0..max`. Si ya
/// estaba afuera —girar puede dejarlo así—, no lo mete de un salto.
fn slide(start: i32, d: f32, len: usize, max: usize) -> i32 {
    let room = max as i32 - len as i32;
    (start + d.floor() as i32).clamp(room.min(0).min(start), room.max(0).max(start))
}

/// Origen y largo, en píxeles, del tramo `a..b` recortado a `0..max`.
fn span(a: f32, b: f32, max: usize) -> (i32, usize) {
    let start = (a.max(0.0) as usize).min(max - 1);
    let end = (b.max(0.0).round() as usize).min(max);
    (start as i32, end.saturating_sub(start).max(1))
}

/// Los píxeles seleccionados. Lo que cae en la caja pero fuera del lazo sale
/// `TRANSPARENT`; el lienzo es opaco, así que no se confunde con un color.
fn selected_pixels(canvas: &Canvas, sel: &Selection) -> Vec<Color32> {
    let Some(r) = sel.r.clip(canvas) else {
        return Vec::new();
    };
    let mut px = canvas.region(r);
    if let Some(poly) = &sel.lasso {
        for (i, c) in px.iter_mut().enumerate() {
            if !in_lasso(r.x + i % r.w, r.y + i / r.w, poly) {
                *c = Color32::TRANSPARENT;
            }
        }
    }
    px
}

/// Si el centro del píxel cae dentro del lazo.
fn in_lasso(x: usize, y: usize, poly: &[Pt]) -> bool {
    point_in_poly((x as f32 + 0.5, y as f32 + 0.5), poly)
}

fn point_in_poly(p: Pt, poly: &[Pt]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return true;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > p.1) != (yj > p.1) && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Caja de todo el lazo, no sólo de su primer y último punto.
fn lasso_bounds(poly: &[Pt], w: usize, h: usize) -> Option<Rect> {
    let first = *poly.first()?;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.0, first.1, first.0, first.1);
    for &(x, y) in &poly[1..] {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    Rect::from_corners(
        (min_x.floor() as i32, min_y.floor() as i32),
        (max_x.ceil() as i32, max_y.ceil() as i32),
        w,
        h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dibujar(d: &mut Doc, a: Pt, b: Pt) {
        d.down(a, false, 3.0);
        d.drag_to(b, false);
        d.up(b);
    }

    /// El ciclo completo de una herramienta tiene que dejar exactamente un paso
    /// en el historial y ser reversible. Si `begin_stroke`/`end_stroke` quedan
    /// desparejos, el deshacer se rompe en silencio.
    #[test]
    fn cada_trazo_deja_un_paso_reversible() {
        let mut d = Doc::new(60, 60);
        let limpio = d.canvas.pixels().to_vec();

        d.tool = Tool::Pencil;
        d.width = 1.0;
        dibujar(&mut d, (10.0, 10.0), (40.0, 40.0));
        assert_eq!(
            d.canvas.undo_len(),
            1,
            "el lápiz no dejó exactamente un paso"
        );
        assert_ne!(d.canvas.pixels(), &limpio[..], "el lápiz no pintó nada");

        d.canvas.undo();
        assert_eq!(
            d.canvas.pixels(),
            &limpio[..],
            "deshacer el lápiz no fue exacto"
        );
    }

    /// El borrador con clic derecho sólo debe tocar el Color 1.
    #[test]
    fn el_borrador_selectivo_respeta_los_otros_colores() {
        let mut d = Doc::new(40, 40);
        d.color1 = Color32::BLACK;
        d.color2 = Color32::WHITE;

        // Dos marcas: una negra (objetivo) y una azul (debe sobrevivir).
        d.canvas.set(20, 20, Color32::BLACK);
        d.canvas.set(21, 20, Color32::BLUE);

        d.tool = Tool::Eraser;
        d.width = 8.0;
        d.down((20.0, 20.0), true, 3.0);
        d.up((20.0, 20.0));

        assert_eq!(
            d.canvas.geti(20, 20).unwrap(),
            Color32::WHITE,
            "no borró el color objetivo"
        );
        assert_eq!(
            d.canvas.geti(21, 20).unwrap(),
            Color32::BLUE,
            "se comió un color que no era"
        );
    }

    /// Mover una selección deja el Color 2 atrás, no blanco ni transparente.
    #[test]
    fn mover_la_seleccion_deja_el_color_dos() {
        let mut d = Doc::new(50, 50);
        d.color2 = Color32::from_rgb(255, 0, 255);
        d.canvas.set(12, 12, Color32::BLACK);

        d.tool = Tool::Select;
        d.down((10.0, 10.0), false, 3.0);
        d.drag_to((20.0, 20.0), false);
        d.up((20.0, 20.0));
        assert!(d.sel.is_some(), "no quedó ninguna selección");

        // Agarrar adentro y arrastrar.
        d.down((15.0, 15.0), false, 3.0);
        d.drag_to((35.0, 35.0), false);
        d.up((35.0, 35.0));

        assert_eq!(
            d.canvas.geti(12, 12).unwrap(),
            d.color2,
            "el hueco no quedó del Color 2"
        );

        let pasos_antes = d.canvas.undo_len();
        d.commit_selection();
        assert!(d.sel.is_none(), "la selección no se confirmó");

        // Mover es UNA cosa para el usuario, así que tiene que ser UN paso.
        // Con dos, el primer Ctrl+Z dejaba el lienzo con el hueco vacío: un
        // estado intermedio que nadie vio nunca.
        assert_eq!(
            d.canvas.undo_len(),
            pasos_antes + 1,
            "mover la selección dejó más de un paso en el historial"
        );
    }

    #[test]
    fn mover_seleccion_al_borde_conserva_todos_los_pixeles() {
        let mut d = Doc::new(20, 20);
        d.canvas.clear_region(Rect::new(2, 2, 5, 5), Color32::RED);

        d.tool = Tool::Select;
        d.down((2.0, 2.0), false, 1.0);
        d.drag_to((6.0, 6.0), false);
        d.up((6.0, 6.0));

        d.down((4.0, 4.0), false, 1.0);
        d.drag_to((30.0, 4.0), false);
        d.up((30.0, 4.0));
        d.commit_selection();

        for y in 2..7 {
            for x in 15..20 {
                assert_eq!(d.canvas.geti(x, y), Some(Color32::RED));
            }
        }
    }

    /// Cambiar de herramienta a mitad de una curva dejaba el estado armado: el
    /// primer clic del lápiz lo consumía la curva, y el `begin_stroke` abierto
    /// se comía el trazo siguiente.
    #[test]
    fn cambiar_de_herramienta_cierra_la_curva_a_medias() {
        let mut d = Doc::new(60, 60);
        d.tool = Tool::Shape;
        d.shape = Shape::Curve;
        d.down((5.0, 5.0), false, 3.0);
        d.drag_to((40.0, 40.0), false);
        d.up((40.0, 40.0));
        assert!(d.is_multistep_active(), "la curva no quedó armada");

        d.set_tool(Tool::Pencil);
        assert!(
            !d.is_multistep_active(),
            "la curva sobrevivió al cambio de herramienta"
        );

        // Y ahora el lápiz pinta de verdad, sin que le roben el clic.
        let antes = d.canvas.pixels().to_vec();
        d.down((10.0, 50.0), false, 3.0);
        d.drag_to((30.0, 50.0), false);
        d.up((30.0, 50.0));
        assert_ne!(
            d.canvas.pixels(),
            &antes[..],
            "el lápiz no pintó tras el cambio"
        );
    }

    /// Pegar tiene que reusar la maquinaria de selección flotante.
    #[test]
    fn pegar_crea_una_seleccion_flotante() {
        let mut d = Doc::new(50, 50);
        let px = vec![Color32::RED; 4 * 4];
        d.paste(4, 4, px);

        let sel = d.sel.as_ref().expect("pegar no creó selección");
        assert_eq!(
            (d.canvas.w, d.canvas.h),
            (50, 50),
            "una imagen pequeña redujo el lienzo"
        );
        assert_eq!(sel.r.x, 0);
        assert_eq!(sel.r.y, 0);
        assert!(sel.px.is_some(), "lo pegado no quedó flotando");
        assert_eq!(d.tool, Tool::Select, "pegar debería activar Seleccionar");

        // Al confirmar, los píxeles bajan al lienzo.
        d.commit_selection();
        assert_eq!(
            d.canvas.geti(1, 1).unwrap(),
            Color32::RED,
            "lo pegado no bajó al lienzo"
        );
    }

    #[test]
    fn pegar_agranda_el_lienzo_sin_encogerlo() {
        let mut d = Doc::new(4, 6);
        d.paste(8, 3, vec![Color32::BLUE; 8 * 3]);

        assert_eq!((d.canvas.w, d.canvas.h), (8, 6));
        let sel = d.sel.as_ref().expect("pegar no creó selección");
        assert_eq!((sel.r.w, sel.r.h), (8, 3));
    }

    #[test]
    fn voltear_actua_sobre_la_seleccion_pegada() {
        let mut d = Doc::new(4, 4);
        d.paste(
            2,
            2,
            vec![Color32::RED, Color32::GREEN, Color32::BLUE, Color32::YELLOW],
        );

        d.flip_horizontal();
        d.flip_vertical();

        assert_eq!(
            d.sel.as_ref().and_then(Selection::pixels),
            Some(vec![
                Color32::YELLOW,
                Color32::BLUE,
                Color32::GREEN,
                Color32::RED,
            ])
        );
    }

    /// Copiar y pegar dentro de la app, sin tocar el sistema operativo.
    #[test]
    fn copiar_y_pegar_interno() {
        let mut d = Doc::new(40, 40);
        d.canvas.set(5, 5, Color32::BLUE);

        d.tool = Tool::Select;
        d.down((4.0, 4.0), false, 3.0);
        d.drag_to((10.0, 10.0), false);
        d.up((10.0, 10.0));
        d.copy_selection();
        assert!(d.clipboard.is_some(), "no copió nada");

        d.sel = None;
        let (w, h, px) = d.clipboard.clone().unwrap();
        d.paste(w, h, px);
        d.commit_selection();
        assert_eq!(
            d.canvas.geti(1, 1).unwrap(),
            Color32::BLUE,
            "no pegó en el origen"
        );
    }

    #[test]
    fn la_seleccion_libre_abarca_todo_el_lazo() {
        let mut d = Doc::new(50, 50);
        d.tool = Tool::Select;
        d.select_mode = SelectMode::FreeForm;
        d.down((10.0, 10.0), false, 1.0);
        d.drag_to((35.0, 10.0), false);
        d.drag_to((35.0, 35.0), false);
        d.drag_to((10.0, 35.0), false);
        d.drag_to((12.0, 12.0), false);
        d.up((12.0, 12.0));

        let sel = d.sel.as_ref().expect("el lazo no creó una selección");
        assert_eq!(sel.r, Rect::new(10, 10, 26, 26).into());
        assert!(sel.lasso.as_ref().is_some_and(|p| p.len() == 5));
    }

    /// Estirar por una manija remuestrea, y remuestrea **desde el original**.
    ///
    /// Lo segundo es lo que se rompe solo: si cada tirón reescalara sobre lo ya
    /// reescalado, agrandar y volver al tamaño de antes dejaría un borrón en
    /// vez de la imagen de partida. Mirando sólo la pantalla no se nota hasta
    /// que ya perdiste el dibujo.
    #[test]
    fn estirar_la_seleccion_y_volver_deja_los_mismos_pixeles() {
        let mut d = Doc::new(20, 20);
        d.canvas.set(3, 3, Color32::RED);

        d.tool = Tool::Select;
        d.down((2.0, 2.0), false, 1.0);
        d.drag_to((6.0, 6.0), false);
        d.up((6.0, 6.0));

        // La manija 4 es la esquina de abajo a la derecha.
        let esquina = d.sel.as_ref().unwrap().handle(4);
        d.down(esquina, false, 1.0);
        let (w0, h0) = {
            let r = d.sel.as_ref().unwrap().r;
            (r.w, r.h)
        };
        let antes = d
            .sel
            .as_ref()
            .unwrap()
            .pixels()
            .expect("levantar dejó píxeles");

        d.drag_to((esquina.0 + w0 as f32, esquina.1 + h0 as f32), false);
        let estirada = d.sel.as_ref().unwrap().pixels().unwrap();
        assert_eq!(
            estirada.len(),
            w0 * 2 * h0 * 2,
            "al doble de ancho y de alto tiene que haber cuatro veces los píxeles"
        );

        d.drag_to(esquina, false);
        d.up(esquina);
        assert_eq!(
            d.sel.as_ref().unwrap().pixels().unwrap(),
            antes,
            "volver al tamaño de antes tiene que dar la imagen de antes"
        );
    }

    #[test]
    fn cruzar_una_manija_refleja_la_seleccion() {
        let mut d = Doc::new(8, 8);
        d.paste(2, 1, vec![Color32::RED, Color32::BLUE]);
        d.sel.as_mut().unwrap().r.x = 4;

        let esquina = d.sel.as_ref().unwrap().handle(4);
        d.down(esquina, false, 0.1);
        d.drag_to((2.0, esquina.1), false);
        assert_eq!(
            d.sel.as_ref().and_then(Selection::pixels),
            Some(vec![Color32::BLUE, Color32::RED])
        );

        d.drag_to(esquina, false);
        assert_eq!(
            d.sel.as_ref().and_then(Selection::pixels),
            Some(vec![Color32::RED, Color32::BLUE])
        );
    }

    #[test]
    fn invertir_respeta_la_seleccion() {
        let mut d = Doc::new(8, 8);
        d.canvas.set(1, 1, Color32::BLACK);
        d.canvas.set(6, 6, Color32::BLACK);
        d.tool = Tool::Select;
        d.down((0.0, 0.0), false, 1.0);
        d.drag_to((3.0, 3.0), false);
        d.up((3.0, 3.0));

        d.invert_selection_colors();

        assert_eq!(d.canvas.geti(1, 1), Some(Color32::WHITE));
        assert_eq!(d.canvas.geti(6, 6), Some(Color32::BLACK));
    }

    #[test]
    fn cargar_cancela_una_figura_multietapa() {
        let mut d = Doc::new(20, 20);
        d.tool = Tool::Shape;
        d.shape = Shape::Curve;
        d.down((2.0, 2.0), false, 1.0);
        d.drag_to((10.0, 10.0), false);
        d.up((10.0, 10.0));
        assert!(d.is_multistep_active());

        d.load(6, 6, vec![Color32::WHITE; 36]);

        assert!(!d.is_multistep_active());
        assert!(!d.canvas.can_undo());
    }

    /// Un triángulo: la esquina (30,30) queda en su caja pero fuera del lazo.
    fn con_lazo() -> Doc {
        let mut d = Doc::new(80, 80);
        d.canvas.set(30, 30, Color32::RED);
        d.canvas.set(12, 12, Color32::BLUE);
        d.tool = Tool::Select;
        d.select_mode = SelectMode::FreeForm;
        d.down((10.0, 10.0), false, 1.0);
        d.drag_to((32.0, 10.0), false);
        d.drag_to((10.0, 32.0), false);
        d.up((10.0, 32.0));
        d
    }

    #[test]
    fn el_lazo_no_toca_lo_que_queda_afuera() {
        let mut d = con_lazo();
        d.copy_selection();
        let (_, _, px) = d.clipboard.clone().unwrap();
        assert!(px.contains(&Color32::BLUE) && !px.contains(&Color32::RED));
        d.delete_selection();
        assert_eq!(d.canvas.geti(30, 30), Some(Color32::RED), "borrar");
        assert_eq!(d.canvas.geti(12, 12), Some(Color32::WHITE), "borrar");

        let mut d = con_lazo();
        d.canvas.set(70, 30, Color32::GREEN);
        dibujar(&mut d, (14.0, 14.0), (54.0, 14.0));
        d.commit_selection();
        assert_eq!(d.canvas.geti(30, 30), Some(Color32::RED), "el origen");
        assert_eq!(d.canvas.geti(70, 30), Some(Color32::GREEN), "el destino");
        assert_eq!(d.canvas.geti(52, 12), Some(Color32::BLUE), "lo movido");

        let mut d = con_lazo();
        d.invert_selection_colors();
        assert_eq!(d.canvas.geti(30, 30), Some(Color32::RED), "invertir");
        assert_eq!(d.canvas.geti(14, 14), Some(Color32::BLACK), "invertir");
    }

    #[test]
    fn mover_dos_veces_es_un_solo_paso() {
        let mut d = con_lazo();
        let antes = d.canvas.pixels().to_vec();
        dibujar(&mut d, (14.0, 14.0), (34.0, 14.0));
        dibujar(&mut d, (34.0, 14.0), (44.0, 14.0));
        d.undo();
        assert_eq!(d.canvas.pixels(), &antes[..]);
        assert!(!d.canvas.can_undo());
    }

    #[test]
    fn pegar_cuenta_como_cambio_sin_guardar() {
        let mut d = Doc::new(50, 50);
        d.paste(4, 4, vec![Color32::RED; 16]);
        assert!(d.canvas.dirty_file);
    }

    #[test]
    fn rehacer_con_una_seleccion_flotando_no_pierde_pixeles() {
        let mut d = Doc::new(60, 60);
        d.canvas.begin_stroke();
        d.canvas.set(12, 12, Color32::RED);
        d.canvas.end_stroke();
        d.canvas.begin_stroke();
        d.canvas.set(50, 50, Color32::BLUE);
        d.canvas.end_stroke();
        d.undo();
        let antes = d.canvas.pixels().to_vec();

        d.tool = Tool::Select;
        dibujar(&mut d, (10.0, 10.0), (20.0, 20.0));
        dibujar(&mut d, (15.0, 15.0), (35.0, 15.0));
        d.redo();
        d.undo();
        assert_eq!(d.canvas.pixels(), &antes[..]);
    }

    #[test]
    fn deshacer_suelta_el_poligono_sin_tocar_lo_anterior() {
        let mut d = Doc::new(60, 60);
        d.canvas.begin_stroke();
        d.canvas.clear_region(Rect::new(5, 5, 40, 40), Color32::RED);
        d.canvas.end_stroke();
        let antes = d.canvas.pixels().to_vec();

        d.tool = Tool::Shape;
        d.shape = Shape::Polygon;
        for p in [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0)] {
            dibujar(&mut d, p, p);
        }
        d.undo();
        assert!(!d.is_multistep_active());
        assert_eq!(d.canvas.pixels(), &antes[..]);
        d.undo();
        assert!(d.canvas.pixels().iter().all(|c| *c == Color32::WHITE));
    }

    #[test]
    fn deshacer_en_medio_de_un_trazo_lo_quita_entero() {
        let mut d = Doc::new(60, 60);
        d.down((5.0, 5.0), false, 1.0);
        d.drag_to((40.0, 5.0), false);
        d.undo();
        d.drag_to((40.0, 40.0), false);
        d.up((40.0, 40.0));
        assert!(d.canvas.pixels().iter().all(|c| *c == Color32::WHITE));
        assert!(!d.canvas.can_undo());
    }

    #[test]
    fn seleccionar_todo_y_pegar_cierran_el_poligono() {
        let empezar = || {
            let mut d = Doc::new(60, 60);
            d.tool = Tool::Shape;
            d.shape = Shape::Polygon;
            dibujar(&mut d, (10.0, 10.0), (10.0, 10.0));
            d
        };
        let mut d = empezar();
        d.select_all();
        assert!(!d.is_multistep_active());
        let mut d = empezar();
        d.paste(1, 1, vec![Color32::RED]);
        assert!(!d.is_multistep_active());
    }

    #[test]
    fn recortar_se_puede_deshacer() {
        let mut d = Doc::new(40, 30);
        d.canvas.set(35, 25, Color32::RED);
        let antes = d.canvas.pixels().to_vec();
        d.tool = Tool::Select;
        dibujar(&mut d, (2.0, 2.0), (11.0, 11.0));
        d.crop_to_selection();
        assert_eq!((d.canvas.w, d.canvas.h), (10, 10));
        d.undo();
        assert_eq!((d.canvas.w, d.canvas.h), (40, 30));
        assert_eq!(d.canvas.pixels(), &antes[..]);
    }

    #[test]
    fn estirar_contra_el_borde_no_corre_el_lado_opuesto() {
        let mut d = Doc::new(60, 60);
        d.paste(10, 10, vec![Color32::RED; 100]);
        d.sel.as_mut().unwrap().r = Rect::new(5, 5, 10, 10).into();
        let h = d.sel.as_ref().unwrap().handle(7);
        d.down(h, false, 1.0);
        d.drag_to((-20.0, h.1), false);
        assert_eq!(d.sel.as_ref().unwrap().r, Rect::new(0, 5, 15, 10).into());
        d.drag_to((900.0, h.1), false);
        assert_eq!(d.sel.as_ref().unwrap().r, Rect::new(15, 5, 45, 10).into());
    }

    /// Agarra el tirador redondo y lo lleva `grados` en el sentido del reloj.
    fn girar(d: &mut Doc, grados: f32, shift: bool) {
        let c = d.sel.as_ref().unwrap().r.center();
        let h = d.rotate_handle(1.0).unwrap();
        d.down(h, false, 1.0);
        assert!(d.turning().is_some(), "no agarró el tirador");
        d.drag_to(turn(h, c, grados.to_radians()), shift);
        d.up(h);
    }

    #[test]
    fn girar_la_seleccion_un_cuarto_es_exacto_y_un_solo_paso() {
        let (r, g, b, w) = (Color32::RED, Color32::GREEN, Color32::BLUE, Color32::WHITE);
        let mut d = Doc::new(20, 20);
        d.paste(4, 2, vec![r, r, g, g, b, b, w, w]);
        d.sel.as_mut().unwrap().r = Rect::new(8, 9, 4, 2).into();
        // 87° con Shift son 90.
        girar(&mut d, 87.0, true);
        d.copy_selection();
        assert_eq!(d.clipboard, Some((2, 4, vec![b, r, b, r, w, g, w, g])));

        // Y tres cuartos más vuelven a los mismos píxeles.
        for _ in 0..3 {
            girar(&mut d, 90.0, true);
        }
        d.copy_selection();
        assert_eq!(d.clipboard, Some((4, 2, vec![r, r, g, g, b, b, w, w])));

        let mut d = Doc::new(40, 40);
        dibujar(&mut d, (10.0, 20.0), (30.0, 20.0));
        let antes = d.canvas.pixels().to_vec();
        d.select_all();
        girar(&mut d, 30.0, false);
        girar(&mut d, 40.0, false);
        d.commit_selection();
        assert_ne!(d.canvas.pixels(), antes);
        assert_eq!(d.canvas.undo_len(), 2);
        d.undo();
        assert_eq!(d.canvas.pixels(), antes);
    }

    #[test]
    fn una_seleccion_girada_llega_a_los_bordes_y_estira_en_sus_ejes() {
        let mut d = Doc::new(60, 60);
        d.paste(40, 4, vec![Color32::RED; 160]);
        d.sel.as_mut().unwrap().r = Rect::new(10, 28, 40, 4).into();
        girar(&mut d, 90.0, true);
        // Parada mide 4 de ancho: tiene que poder llegar a la izquierda.
        d.down((30.0, 30.0), false, 1.0);
        d.drag_to((-50.0, 30.0), false);
        d.up((0.0, 0.0));
        assert_eq!(d.sel.as_ref().unwrap().bounds().x, 0);

        // El lado derecho de la caja quedó abajo: estira el largo, no el ancho.
        let (fija, manija) = {
            let s = d.sel.as_ref().unwrap();
            (s.handle(7), s.handle(3))
        };
        d.down(manija, false, 1.0);
        d.drag_to((manija.0, manija.1 - 10.0), false);
        let s = d.sel.as_ref().unwrap();
        assert_eq!((s.r.w, s.r.h), (30, 4));
        assert!(dist(s.handle(7), fija) < 1.0, "se corrió el lado opuesto");
    }

    #[test]
    fn la_vista_previa_es_lo_que_queda_al_soltar() {
        let mut d = Doc::new(80, 80);
        d.set_tool(Tool::Shape);
        d.width = 8.0;
        for (shape, outline, fill) in [
            (Shape::Line, Stroke::Solid, Stroke::None),
            (Shape::Rectangle, Stroke::Crayon, Stroke::Watercolor),
        ] {
            (d.shape, d.outline, d.fill_style) = (shape, outline, fill);
            let antes = d.canvas.pixels().to_vec();
            d.down((20.0, 20.0), false, 1.0);
            // Pasarse y volver no deja restos.
            d.drag_to((75.0, 75.0), false);
            d.drag_to((50.0, 40.0), false);
            let previa = d.canvas.pixels().to_vec();
            assert_ne!(previa, antes);
            d.up((50.0, 40.0));
            assert_eq!(d.canvas.pixels(), previa);
            d.undo();
            assert_eq!(d.canvas.pixels(), antes);
        }
    }

    #[test]
    fn el_borrador_selectivo_no_deja_huecos() {
        let mut d = Doc::new(100, 20);
        d.canvas
            .clear_region(Rect::new(0, 0, 100, 20), Color32::BLACK);
        d.tool = Tool::Eraser;
        d.width = 8.0;
        d.down((10.0, 10.0), true, 1.0);
        d.drag_to((90.0, 10.0), false);
        d.up((90.0, 10.0));
        assert!((10..90).all(|x| d.canvas.geti(x, 10) == Some(Color32::WHITE)));
    }
}
