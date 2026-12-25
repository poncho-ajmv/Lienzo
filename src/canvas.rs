//! Motor de píxeles. Cero UI.
//!
//! La única dependencia es `ecolor`, por el tipo de color: guardar el buffer como
//! `Vec<Color32>` premultiplicado es lo que permite subirlo a la GPU con
//! `bytemuck::cast_slice`, sin recorrer píxel por píxel.
//!
//! La idea central es el historial: en vez de guardar una copia del lienzo por
//! paso (2,9 MB a 1152×648), guarda sólo el rectángulo que el trazo ensució.

use ecolor::Color32;

/// Presupuesto del historial, en bytes. Se cuenta en memoria y no en cantidad de
/// pasos: así unos trazos chicos dan miles de niveles de deshacer, y unas pocas
/// operaciones que tocan todo el lienzo degradan con gracia.
pub const MAX_UNDO_BYTES: usize = 256 << 20;

/// Tope de píxeles de un lienzo: 512 MB por copia. Más que eso agota la memoria.
const MAX_PIXELS: usize = 1 << 27;

/// Si un lienzo de `w` × `h` entra en memoria y en una textura de lado `max_side`.
pub fn fits(w: usize, h: usize, max_side: usize) -> bool {
    w <= max_side && h <= max_side && w.saturating_mul(h) <= MAX_PIXELS
}

/// Si `n` capas de `w` × `h` entran en memoria.
pub fn layers_fit(w: usize, h: usize, n: usize) -> bool {
    w.saturating_mul(h).saturating_mul(n) <= MAX_PIXELS
}

/// Origen y tamaño de la caja que contiene un lienzo sesgado: `(x, y, ancho, alto)`.
/// El sesgo vertical se aplica sobre el ancho ya sesgado, así que uno agranda al otro.
fn skew_box(w: usize, h: usize, tx: f32, ty: f32) -> (f32, f32, usize, usize) {
    let (w, h) = (w as f32, h as f32);
    let (mut x0, mut y0, mut x1, mut y1) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (x, y) in [(w, 0.0), (0.0, h), (w, h)] {
        let sx = x + tx * y;
        let sy = y + ty * sx;
        (x0, y0) = (x0.min(sx), y0.min(sy));
        (x1, y1) = (x1.max(sx), y1.max(sy));
    }
    (x0, y0, (x1 - x0).ceil() as usize, (y1 - y0).ceil() as usize)
}

/// El tamaño que tendría el lienzo después de `Canvas::skew`.
pub fn skewed_size(w: usize, h: usize, deg_x: f32, deg_y: f32) -> (usize, usize) {
    let (tx, ty) = (deg_x.to_radians().tan(), deg_y.to_radians().tan());
    let (_, _, w, h) = skew_box(w, h, tx, ty);
    (w, h)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    pub fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    /// Rectángulo entre dos puntos cualesquiera, ya ordenado y recortado.
    pub fn from_corners(a: (i32, i32), b: (i32, i32), w: usize, h: usize) -> Option<Self> {
        let x0 = a.0.min(b.0).max(0) as usize;
        let y0 = a.1.min(b.1).max(0) as usize;
        let x1 = (a.0.max(b.0) + 1).max(0) as usize;
        let y1 = (a.1.max(b.1) + 1).max(0) as usize;
        let x1 = x1.min(w);
        let y1 = y1.min(h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    pub fn union(self, o: Self) -> Self {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Self {
            x,
            y,
            w: x1 - x,
            h: y1 - y,
        }
    }

    pub fn area(self) -> usize {
        self.w * self.h
    }
}

/// Una capa. Los píxeles de la capa **activa** no están acá sino en `Canvas::px`:
/// así las herramientas pintan sobre un buffer suelto, sin indirección por píxel.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    /// De 0 a 100.
    pub opacity: u8,
    /// Es un fondo sin huecos, como el lienzo blanco de Paint: borrar deja el
    /// Color 2. En las demás capas borrar deja transparente.
    pub solid: bool,
    pub px: Vec<Color32>,
}

impl Layer {
    fn new(name: String, solid: bool, px: Vec<Color32>) -> Self {
        Self {
            name,
            visible: true,
            opacity: 100,
            solid,
            px,
        }
    }

    /// La misma capa con otros píxeles.
    fn with(&self, px: Vec<Color32>) -> Self {
        Self {
            name: self.name.clone(),
            px,
            ..*self
        }
    }
}

/// Un cambio que se puede aplicar. Aplicarlo devuelve el que lo deshace, así que
/// deshacer, rehacer y hacer son la misma función.
enum Patch {
    /// Los píxeles de un rectángulo de una capa.
    Region {
        layer: usize,
        r: Rect,
        px: Vec<Color32>,
    },
    /// Todo el dibujo: para lo que cambia el tamaño.
    Whole {
        size: (usize, usize),
        active: usize,
        layers: Vec<Layer>,
    },
    Insert(usize, Layer),
    Remove(usize),
    Swap(usize, usize),
    Meta {
        layer: usize,
        name: String,
        visible: bool,
        opacity: u8,
    },
    /// Varios en un solo paso. Se aplican del último al primero.
    Group(Vec<Patch>),
}

impl Patch {
    fn bytes(&self) -> usize {
        let px = |n: usize| n * std::mem::size_of::<Color32>();
        match self {
            Self::Region { px: p, .. } => px(p.len()),
            Self::Whole { layers, .. } => px(layers.iter().map(|l| l.px.len()).sum()),
            Self::Insert(_, l) => px(l.px.len()),
            Self::Group(all) => all.iter().map(Self::bytes).sum(),
            _ => 0,
        }
    }
}

/// Pone `s` encima de `d`. Los dos están premultiplicados.
#[inline]
fn over(d: Color32, s: Color32) -> Color32 {
    let rest = 255 - s.a() as u32;
    if rest == 0 || d == Color32::TRANSPARENT {
        return s;
    }
    let mix = |s: u8, d: u8| (s as u32 + (d as u32 * rest + 127) / 255).min(255) as u8;
    Color32::from_rgba_premultiplied(
        mix(s.r(), d.r()),
        mix(s.g(), d.g()),
        mix(s.b(), d.b()),
        mix(s.a(), d.a()),
    )
}

/// `c` con su opacidad multiplicada por `percent`.
#[inline]
fn fade(c: Color32, percent: u8) -> Color32 {
    if percent >= 100 {
        return c;
    }
    let f = |v: u8| ((v as u32 * percent as u32 + 50) / 100) as u8;
    Color32::from_rgba_premultiplied(f(c.r()), f(c.g()), f(c.b()), f(c.a()))
}

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    /// Los píxeles de la capa activa.
    px: Vec<Color32>,
    /// De abajo hacia arriba.
    layers: Vec<Layer>,
    active: usize,
    /// Sube con cada cambio: el autoguardado sabe si hay algo nuevo.
    pub rev: u64,
    /// Copia tomada al empezar el trazo. Se reusa siempre: una sola asignación en
    /// toda la vida del programa, después es sólo un memcpy.
    scratch: Vec<Color32>,
    /// Lo ensuciado por el trazo en curso. Alimenta el historial.
    dirty: Option<Rect>,
    /// Si hay un `begin_stroke` sin su `end_stroke`.
    stroke: bool,
    /// Lo ensuciado desde el último frame. Alimenta `set_partial` en la GPU.
    upload: Option<Rect>,
    undo: Vec<Patch>,
    redo: Vec<Patch>,
    undo_bytes: usize,
    /// Se pone en true en cada cambio; el título de la ventana lo mira.
    pub dirty_file: bool,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        assert!(w > 0 && h > 0, "el lienzo no puede tener lado cero");
        Self {
            w,
            h,
            px: vec![Color32::WHITE; w * h],
            layers: vec![Layer::new(String::new(), true, Vec::new())],
            active: 0,
            rev: 0,
            scratch: Vec::new(),
            dirty: None,
            stroke: false,
            upload: None,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_bytes: 0,
            dirty_file: false,
        }
    }

    /// La capa activa sola. Lo que se ve es `flatten`.
    #[cfg(test)]
    pub fn pixels(&self) -> &[Color32] {
        &self.px
    }

    pub fn undo_bytes(&self) -> usize {
        self.undo_bytes
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    #[inline]
    pub fn geti(&self, x: i32, y: i32) -> Option<Color32> {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            None
        } else {
            Some(self.px[y as usize * self.w + x as usize])
        }
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, c: Color32) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.w || y >= self.h {
            return;
        }
        self.px[y * self.w + x] = c;
        self.mark(Rect { x, y, w: 1, h: 1 });
    }

    /// Mezcla `c` sobre el píxel con opacidad `a` (0..=1). Para pinceles suaves:
    /// crayón, acuarela, marcador, aerógrafo.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: Color32, a: f32) {
        if a <= 0.0 {
            return;
        }
        if a >= 1.0 {
            self.set(x, y, c);
            return;
        }
        let Some(d) = self.geti(x, y) else { return };
        let mix = |s: u8, d: u8| {
            (s as f32 * a + d as f32 * (1.0 - a * c.a() as f32 / 255.0))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let out = Color32::from_rgba_premultiplied(
            mix(c.r(), d.r()),
            mix(c.g(), d.g()),
            mix(c.b(), d.b()),
            mix(c.a(), d.a()),
        );
        self.set(x, y, out);
    }

    /// Recorta acá y no en cada llamador: es el único punto por donde pasan
    /// todos, y un rectángulo que se sale del lienzo termina indexando fuera de
    /// rango en `extract` cuando lo consume el historial o la subida a la GPU.
    fn mark(&mut self, r: Rect) {
        let r = clip(r, self.w, self.h);
        if r.area() == 0 {
            return;
        }
        self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
        self.upload = Some(self.upload.map_or(r, |u| u.union(r)));
        self.touch();
    }

    pub fn touch(&mut self) {
        self.dirty_file = true;
        self.rev += 1;
    }

    /// Un documento nuevo no comparte historial con el anterior.
    fn reset_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.dirty = None;
        self.stroke = false;
        self.scratch.clear();
    }

    /// Fuerza que el próximo frame suba el lienzo entero. Se usa tras cargar,
    /// redimensionar o rotar, donde cambió todo.
    pub fn mark_all(&mut self) {
        self.upload = Some(Rect {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        });
    }

    /// La UI lo consume cada frame para subir sólo esa zona a la textura.
    pub fn take_upload(&mut self) -> Option<Rect> {
        self.upload.take()
    }

    /// Si hay un trazo abierto. Sirve para no abrir uno adentro de otro y
    /// terminar con dos pasos de historial donde el usuario hizo una sola cosa.
    pub fn stroke_open(&self) -> bool {
        self.stroke
    }

    pub fn begin_stroke(&mut self) {
        // Abrir dos veces descartaba en silencio todo lo pintado desde la
        // primera: el trazo anterior se cierra antes.
        if self.stroke {
            self.end_stroke();
        }
        self.scratch.clear();
        self.scratch.extend_from_slice(&self.px);
        self.dirty = None;
        self.stroke = true;
    }

    /// Borra lo pintado por el trazo en curso y lo deja abierto. Es la vista
    /// previa de las formas: se pintan de verdad y se rehacen en cada tirón.
    pub fn restart_stroke(&mut self) {
        if !self.stroke {
            return;
        }
        if let Some(r) = self.dirty {
            let px = extract(&self.scratch, self.w, r);
            blit(&mut self.px, self.w, r, &px);
            self.mark(r);
            self.dirty = None;
        }
    }

    pub fn end_stroke(&mut self) {
        // Sin trazo abierto, `scratch` es de una operación anterior.
        if !std::mem::take(&mut self.stroke) {
            return;
        }
        let Some(r) = self.dirty.take() else { return };
        let px = extract(&self.scratch, self.w, r);
        self.record(Patch::Region {
            layer: self.active,
            r,
            px,
        });
    }

    fn record(&mut self, inverse: Patch) {
        self.push_undo(inverse);
        self.redo.clear();
    }

    /// Hace un cambio y lo deja en el historial.
    fn run(&mut self, p: Patch) {
        self.end_stroke();
        let inverse = self.apply(p);
        self.dirty = None;
        self.record(inverse);
    }

    fn push_undo(&mut self, p: Patch) {
        self.undo_bytes += p.bytes();
        self.undo.push(p);
        // Se descarta lo más viejo, nunca el último paso: quedarse sin ningún
        // deshacer sorprende más que quedarse sin memoria.
        while self.undo_bytes > MAX_UNDO_BYTES && self.undo.len() > 1 {
            let old = self.undo.remove(0);
            self.undo_bytes -= old.bytes();
        }
    }

    pub fn undo(&mut self) {
        self.step(true);
    }

    pub fn redo(&mut self) {
        self.step(false);
    }

    fn step(&mut self, undoing: bool) {
        let popped = if undoing {
            self.undo.pop()
        } else {
            self.redo.pop()
        };
        let Some(p) = popped else { return };
        if undoing {
            self.undo_bytes -= p.bytes();
        }
        let inverse = self.apply(p);
        self.dirty = None; // deshacer no es un trazo
        if undoing {
            self.redo.push(inverse);
        } else {
            self.push_undo(inverse);
        }
    }

    fn apply(&mut self, p: Patch) -> Patch {
        match p {
            Patch::Region { layer, r, px } => {
                self.select_layer(layer);
                let old = extract(&self.px, self.w, r);
                blit(&mut self.px, self.w, r, &px);
                self.mark(r);
                Patch::Region { layer, r, px: old }
            }
            Patch::Whole {
                size,
                active,
                layers,
            } => {
                let old = (self.w, self.h);
                (self.w, self.h) = size;
                self.edit_layers(|all, now| Patch::Whole {
                    size: old,
                    active: std::mem::replace(now, active),
                    layers: std::mem::replace(all, layers),
                })
            }
            Patch::Insert(at, layer) => self.edit_layers(|all, now| {
                all.insert(at, layer);
                *now = at;
                Patch::Remove(at)
            }),
            Patch::Remove(at) => self.edit_layers(|all, now| {
                let layer = all.remove(at);
                *now = at.saturating_sub(1);
                Patch::Insert(at, layer)
            }),
            Patch::Swap(a, b) => self.edit_layers(|all, now| {
                all.swap(a, b);
                *now = match *now {
                    n if n == a => b,
                    n if n == b => a,
                    n => n,
                };
                Patch::Swap(a, b)
            }),
            Patch::Meta {
                layer,
                name,
                visible,
                opacity,
            } => self.edit_layers(|all, _| {
                let l = &mut all[layer];
                Patch::Meta {
                    layer,
                    name: std::mem::replace(&mut l.name, name),
                    visible: std::mem::replace(&mut l.visible, visible),
                    opacity: std::mem::replace(&mut l.opacity, opacity),
                }
            }),
            Patch::Group(all) => {
                Patch::Group(all.into_iter().rev().map(|p| self.apply(p)).collect())
            }
        }
    }

    /// Presta la lista con los píxeles de la activa en su lugar, y después saca
    /// los de la que haya quedado activa.
    fn edit_layers<T>(&mut self, f: impl FnOnce(&mut Vec<Layer>, &mut usize) -> T) -> T {
        self.layers[self.active].px = std::mem::take(&mut self.px);
        let out = f(&mut self.layers, &mut self.active);
        self.px = std::mem::take(&mut self.layers[self.active].px);
        self.mark_all();
        self.touch();
        out
    }

    // ---- capas ----

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn active_layer(&self) -> &Layer {
        &self.layers[self.active]
    }

    /// Una copia de las capas con sus píxeles, incluida la activa.
    pub fn layers_copy(&self) -> Vec<Layer> {
        let mut all = self.layers.clone();
        all[self.active].px = self.px.clone();
        all
    }

    /// Elegir capa no es un cambio: no ensucia el archivo ni se deshace.
    pub fn select_layer(&mut self, i: usize) {
        if i == self.active || i >= self.layers.len() {
            return;
        }
        self.end_stroke();
        self.layers[self.active].px = std::mem::take(&mut self.px);
        self.px = std::mem::take(&mut self.layers[i].px);
        self.active = i;
    }

    /// Agrega una capa vacía encima de la activa.
    pub fn add_layer(&mut self, name: String) {
        let px = vec![Color32::TRANSPARENT; self.w * self.h];
        self.run(Patch::Insert(self.active + 1, Layer::new(name, false, px)));
    }

    pub fn duplicate_layer(&mut self, name: String) {
        let mut copy = self.active_layer().with(self.px.clone());
        copy.name = name;
        self.run(Patch::Insert(self.active + 1, copy));
    }

    pub fn remove_layer(&mut self) {
        if self.layers.len() > 1 {
            self.run(Patch::Remove(self.active));
        }
    }

    /// Cambia la capa activa de lugar con la de arriba o la de abajo.
    pub fn move_layer(&mut self, up: bool) {
        let to = if up {
            self.active + 1
        } else {
            self.active.wrapping_sub(1)
        };
        if to < self.layers.len() {
            self.run(Patch::Swap(self.active, to));
        }
    }

    pub fn can_merge_down(&self) -> bool {
        self.active > 0 && self.layers[self.active].visible && self.layers[self.active - 1].visible
    }

    /// Funde la capa activa con la de abajo, tal como se ven.
    pub fn merge_down(&mut self) {
        if !self.can_merge_down() {
            return;
        }
        self.end_stroke();
        let low = self.active - 1;
        let (a, b) = (&self.layers[self.active], &self.layers[low]);
        let px = b.px.iter().zip(&self.px);
        let px = px
            .map(|(d, s)| over(fade(*d, b.opacity), fade(*s, a.opacity)))
            .collect();
        self.run(Patch::Group(vec![
            Patch::Remove(self.active),
            Patch::Meta {
                layer: low,
                name: b.name.clone(),
                visible: true,
                opacity: 100,
            },
            Patch::Region {
                layer: low,
                r: Rect::new(0, 0, self.w, self.h),
                px,
            },
        ]));
    }

    pub fn set_layer(&mut self, layer: usize, name: String, visible: bool, opacity: u8) {
        let l = &self.layers[layer];
        if (&l.name, l.visible, l.opacity) == (&name, visible, opacity) {
            return;
        }
        // Arrastrar la opacidad o escribir el nombre es un solo paso, no uno por
        // cada valor intermedio.
        let same = self.redo.is_empty()
            && visible == l.visible
            && matches!(self.undo.last(), Some(Patch::Meta { layer: i, visible: v, .. })
                if *i == layer && *v == visible);
        let p = Patch::Meta {
            layer,
            name,
            visible,
            opacity,
        };
        if same {
            self.apply(p);
        } else {
            self.run(p);
        }
    }

    // ---- lo que se ve ----

    /// Lo que deja borrar en la capa activa: `bg` en el fondo, nada en el resto.
    pub fn hole(&self, bg: Color32) -> Color32 {
        if self.active_layer().solid {
            bg
        } else {
            Color32::TRANSPARENT
        }
    }

    /// Todas las capas visibles, compuestas.
    pub fn composite(&self, r: Rect) -> Vec<Color32> {
        if let [l] = &self.layers[..] {
            if l.visible && l.opacity >= 100 {
                return extract(&self.px, self.w, r);
            }
        }
        let mut out = vec![Color32::TRANSPARENT; r.area()];
        for (i, l) in self.layers.iter().enumerate().filter(|(_, l)| l.visible) {
            let px = if i == self.active { &self.px } else { &l.px };
            for (row, out) in out.chunks_exact_mut(r.w).enumerate() {
                let a = (r.y + row) * self.w + r.x;
                for (d, s) in out.iter_mut().zip(&px[a..a + r.w]) {
                    *d = over(*d, fade(*s, l.opacity));
                }
            }
        }
        out
    }

    pub fn flatten(&self) -> Vec<Color32> {
        self.composite(Rect::new(0, 0, self.w, self.h))
    }

    /// El color que se ve en un punto, para el cuentagotas.
    pub fn visible_color(&self, x: i32, y: i32) -> Option<Color32> {
        self.geti(x, y)?;
        let c = self.composite(Rect::new(x as usize, y as usize, 1, 1))[0];
        (c.a() > 0).then(|| {
            let [r, g, b, _] = c.to_srgba_unmultiplied();
            Color32::from_rgb(r, g, b)
        })
    }

    /// Relleno por líneas de barrido, 4 vecinos, tolerancia cero — como Paint.
    /// La tolerancia cero es la razón por la que el lápiz y los contornos no
    /// llevan antialiasing: con bordes suavizados el balde deja halos.
    pub fn fill(&mut self, x: i32, y: i32, c: Color32) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.w || y >= self.h {
            return;
        }
        let target = self.px[y * self.w + x];
        if target == c {
            return;
        }

        let (w, n) = (self.w, self.px.len());
        let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + 1, y + 1);
        let mut stack = vec![y * w + x];

        while let Some(i) = stack.pop() {
            if self.px[i] != target {
                continue;
            }
            let row = i / w * w;
            let mut l = i;
            let mut r = i;
            while l > row && self.px[l - 1] == target {
                l -= 1;
            }
            while r + 1 < row + w && self.px[r + 1] == target {
                r += 1;
            }
            for k in l..=r {
                self.px[k] = c;
                if k >= w && self.px[k - w] == target {
                    stack.push(k - w);
                }
                if k + w < n && self.px[k + w] == target {
                    stack.push(k + w);
                }
            }
            let ry = row / w;
            x0 = x0.min(l - row);
            x1 = x1.max(r - row + 1);
            y0 = y0.min(ry);
            y1 = y1.max(ry + 1);
        }

        self.mark(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        });
    }

    /// Reemplaza sólo los píxeles que coinciden con `from`. Es el borrador
    /// selectivo del clic derecho, una de las funciones más queridas de Paint.
    pub fn replace_color_in(&mut self, r: Rect, from: Color32, to: Color32) {
        if from == to {
            return;
        }
        let mut touched = false;
        for y in r.y..(r.y + r.h).min(self.h) {
            for x in r.x..(r.x + r.w).min(self.w) {
                if self.px[y * self.w + x] == from {
                    self.px[y * self.w + x] = to;
                    touched = true;
                }
            }
        }
        // Sin este guardia, pasar el borrador selectivo por una zona donde no
        // hay nada del color objetivo ensuciaría el archivo y forzaría una
        // subida a la GPU para no cambiar ni un píxel.
        if touched {
            self.mark(r);
        }
    }

    // ---- región: copiar, pegar, limpiar ----

    pub fn region(&self, r: Rect) -> Vec<Color32> {
        extract(&self.px, self.w, r)
    }

    /// Baja `src` encima de la capa. Los huecos (`TRANSPARENT`: lo de afuera de un
    /// lazo) no tapan nada, y los píxeles iguales a `key` se saltean: es la
    /// "selección transparente" de Paint.
    pub fn put_region(&mut self, r: Rect, src: &[Color32], key: Option<Color32>) {
        for (row, y) in (r.y as i32..r.y as i32 + r.h as i32).enumerate() {
            for (col, x) in (r.x as i32..r.x as i32 + r.w as i32).enumerate() {
                let c = src[row * r.w + col];
                if c == Color32::TRANSPARENT || Some(c) == key {
                    continue;
                }
                if let Some(d) = self.geti(x, y) {
                    self.set(x, y, over(d, c));
                }
            }
        }
    }

    pub fn clear_region(&mut self, r: Rect, c: Color32) {
        let r = clip(r, self.w, self.h);
        if r.area() == 0 {
            return;
        }
        for y in r.y..r.y + r.h {
            self.px[y * self.w + r.x..y * self.w + r.x + r.w].fill(c);
        }
        self.mark(r);
    }

    pub fn invert_region(&mut self, r: Rect) {
        let r = clip(r, self.w, self.h);
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let c = self.px[y * self.w + x];
                self.px[y * self.w + x] = invert(c);
            }
        }
        self.mark(r);
    }

    // ---- operaciones sobre todo el dibujo ----
    // Valen para todas las capas y se registran enteras, no con trazos.

    /// Rehace cada capa con `f(píxeles, relleno)` y deja el dibujo de `w` × `h`.
    /// El relleno es `bg` en el fondo y transparente en las demás.
    fn transform(
        &mut self,
        (w, h): (usize, usize),
        bg: Color32,
        f: impl Fn(&[Color32], Color32) -> Vec<Color32>,
    ) {
        self.end_stroke();
        let layers = self
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let px = if i == self.active { &self.px } else { &l.px };
                let fill = if l.solid { bg } else { Color32::TRANSPARENT };
                l.with(f(px, fill))
            })
            .collect();
        self.run(Patch::Whole {
            size: (w, h),
            active: self.active,
            layers,
        });
    }

    /// Se queda sólo con `r`, que tiene que caber en el lienzo.
    pub fn crop(&mut self, r: Rect) {
        let w = self.w;
        self.transform((r.w, r.h), Color32::WHITE, |px, _| extract(px, w, r));
    }

    /// Cambia el tamaño del lienzo sin escalar la imagen (recorta o agranda).
    /// El área nueva se rellena con `bg`, como los tiradores de Paint.
    pub fn resize_canvas(&mut self, w: usize, h: usize, bg: Color32) {
        if w == 0 || h == 0 || (w == self.w && h == self.h) {
            return;
        }
        let ow = self.w;
        let (cw, ch) = (w.min(self.w), h.min(self.h));
        self.transform((w, h), bg, |px, fill| {
            let mut out = vec![fill; w * h];
            for y in 0..ch {
                out[y * w..y * w + cw].copy_from_slice(&px[y * ow..y * ow + cw]);
            }
            out
        });
    }

    /// Escala la imagen (esto sí es "Cambiar tamaño" de Paint). Vecino más
    /// cercano, igual que Paint: mantiene el pixel art nítido.
    /// `ponytail:` vecino más cercano. Si alguien pide reducciones suaves,
    /// acá va un promedio de área.
    pub fn scale(&mut self, w: usize, h: usize) {
        if w == 0 || h == 0 || (w == self.w && h == self.h) {
            return;
        }
        let (ow, oh) = (self.w, self.h);
        self.transform((w, h), Color32::WHITE, |px, fill| {
            let mut out = vec![fill; w * h];
            for y in 0..h {
                let sy = y * oh / h;
                for x in 0..w {
                    out[y * w + x] = px[sy * ow + x * ow / w];
                }
            }
            out
        });
    }

    pub fn flip_horizontal(&mut self) {
        let w = self.w;
        self.transform((w, self.h), Color32::WHITE, |px, _| {
            let mut out = px.to_vec();
            out.chunks_exact_mut(w).for_each(<[_]>::reverse);
            out
        });
    }

    pub fn flip_vertical(&mut self) {
        let w = self.w;
        self.transform((w, self.h), Color32::WHITE, |px, _| {
            px.rchunks_exact(w).flatten().copied().collect()
        });
    }

    /// `quarters` en sentido horario: 1 = 90°, 2 = 180°, 3 = 270°.
    pub fn rotate(&mut self, quarters: u32) {
        let q = quarters % 4;
        if q == 0 {
            return;
        }
        let (w, h) = (self.w, self.h);
        let (nw, nh) = if q == 2 { (w, h) } else { (h, w) };
        self.transform((nw, nh), Color32::WHITE, |px, fill| {
            let mut out = vec![fill; nw * nh];
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = match q {
                        1 => (h - 1 - y, x),
                        2 => (w - 1 - x, h - 1 - y),
                        _ => (y, w - 1 - x),
                    };
                    out[dy * nw + dx] = px[y * w + x];
                }
            }
            out
        });
    }

    /// Sesga la imagen en grados. Agranda el lienzo para contener el
    /// paralelogramo y rellena las esquinas con `bg`, como Paint.
    pub fn skew(&mut self, deg_x: f32, deg_y: f32, bg: Color32) {
        let tx = deg_x.to_radians().tan();
        let ty = deg_y.to_radians().tan();
        if tx == 0.0 && ty == 0.0 {
            return;
        }
        let (w, h) = (self.w, self.h);
        let (x0, y0, nw, nh) = skew_box(w, h, tx, ty);
        self.transform((nw, nh), bg, |px, fill| {
            let mut out = vec![fill; nw * nh];
            for dy in 0..nh {
                for dx in 0..nw {
                    // Transformada inversa: de destino a origen.
                    let fx = dx as f32 + x0;
                    let fy = dy as f32 + y0;
                    let sy = fy - ty * fx;
                    let sx = fx - tx * sy;
                    if sx >= 0.0 && sy >= 0.0 && (sx as usize) < w && (sy as usize) < h {
                        out[dy * nw + dx] = px[sy as usize * w + sx as usize];
                    }
                }
            }
            out
        });
    }

    /// Reemplaza todo el contenido (abrir un archivo).
    pub fn load(&mut self, w: usize, h: usize, px: Vec<Color32>) {
        let solid = px.iter().all(|c| c.a() == 255);
        self.load_layers(w, h, vec![Layer::new(String::new(), solid, px)], 0);
    }

    pub fn load_layers(&mut self, w: usize, h: usize, layers: Vec<Layer>, active: usize) {
        debug_assert!(layers.iter().all(|l| l.px.len() == w * h));
        self.reset_history();
        (self.w, self.h) = (w, h);
        self.layers = layers;
        self.active = active;
        self.px = std::mem::take(&mut self.layers[active].px);
        self.mark_all();
        self.touch();
        self.dirty_file = false;
    }
}

/// El negativo, sin tocar la transparencia.
pub fn invert(c: Color32) -> Color32 {
    let a = c.a();
    Color32::from_rgba_premultiplied(a - c.r(), a - c.g(), a - c.b(), a)
}

fn clip(r: Rect, w: usize, h: usize) -> Rect {
    let x = r.x.min(w);
    let y = r.y.min(h);
    Rect {
        x,
        y,
        w: (r.x + r.w).min(w).saturating_sub(x),
        h: (r.y + r.h).min(h).saturating_sub(y),
    }
}

fn extract(src: &[Color32], stride: usize, r: Rect) -> Vec<Color32> {
    let mut out = Vec::with_capacity(r.area());
    for y in r.y..r.y + r.h {
        let a = y * stride + r.x;
        out.extend_from_slice(&src[a..a + r.w]);
    }
    out
}

fn blit(dst: &mut [Color32], stride: usize, r: Rect, src: &[Color32]) {
    for (row, y) in (r.y..r.y + r.h).enumerate() {
        let a = y * stride + r.x;
        dst[a..a + r.w].copy_from_slice(&src[row * r.w..(row + 1) * r.w]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Las dos cosas que pueden romperse en silencio: que deshacer no devuelva
    /// el bitmap exacto, y que el relleno se desborde o deje bordes sin pintar.
    #[test]
    fn undo_es_exacto_y_el_relleno_respeta_los_bordes() {
        let mut c = Canvas::new(64, 48);
        let limpio = c.pixels().to_vec();

        // Una caja hueca de borde negro, de (10,10) a (30,30).
        c.begin_stroke();
        for x in 10..=30 {
            c.set(x, 10, Color32::BLACK);
            c.set(x, 30, Color32::BLACK);
        }
        for y in 10..=30 {
            c.set(10, y, Color32::BLACK);
            c.set(30, y, Color32::BLACK);
        }
        c.end_stroke();
        let con_caja = c.pixels().to_vec();

        // El rectángulo sucio es la caja, no el lienzo entero. Ese es el punto.
        assert_eq!(c.undo_bytes(), 21 * 21 * 4, "el historial guardó de más");

        // Rellenar adentro no debe escaparse por ningún lado.
        c.begin_stroke();
        c.fill(20, 20, Color32::RED);
        c.end_stroke();

        assert_eq!(
            c.geti(20, 20).unwrap(),
            Color32::RED,
            "no rellenó el interior"
        );
        assert_eq!(
            c.geti(11, 11).unwrap(),
            Color32::RED,
            "no llegó a la esquina interior"
        );
        assert_eq!(c.geti(10, 10).unwrap(), Color32::BLACK, "se comió el borde");
        assert_eq!(
            c.geti(31, 20).unwrap(),
            Color32::WHITE,
            "se filtró hacia afuera"
        );
        assert_eq!(
            c.geti(0, 0).unwrap(),
            Color32::WHITE,
            "se filtró hasta el origen"
        );

        // Ida y vuelta: byte a byte, no "parecido".
        c.undo();
        assert_eq!(
            c.pixels(),
            &con_caja[..],
            "deshacer el relleno no fue exacto"
        );
        c.undo();
        assert_eq!(c.pixels(), &limpio[..], "deshacer la caja no fue exacto");

        c.redo();
        assert_eq!(c.pixels(), &con_caja[..], "rehacer la caja no fue exacto");
        c.redo();
        assert_eq!(
            c.geti(20, 20).unwrap(),
            Color32::RED,
            "rehacer el relleno no funcionó"
        );

        // Deshacer de más no debe romper ni hacer nada raro.
        for _ in 0..5 {
            c.undo();
        }
        assert_eq!(
            c.pixels(),
            &limpio[..],
            "deshacer de más corrompió el lienzo"
        );
        assert_eq!(c.undo_len(), 0);
    }

    #[test]
    fn rellenar_del_mismo_color_no_hace_nada() {
        let mut c = Canvas::new(8, 8);
        c.fill(0, 0, Color32::WHITE);
        assert!(c.take_upload().is_none(), "marcó trabajo que no hizo");
    }

    /// Rotar cuatro veces tiene que devolver exactamente la imagen original;
    /// si los índices están mal, esto lo caza enseguida.
    #[test]
    fn rotar_cuatro_veces_vuelve_al_origen() {
        let mut c = Canvas::new(7, 3); // no cuadrado, a propósito
        c.set(0, 0, Color32::RED);
        c.set(6, 0, Color32::from_rgb(0, 255, 0));
        c.set(0, 2, Color32::BLUE);
        let original = c.pixels().to_vec();

        for _ in 0..4 {
            c.rotate(1);
        }
        assert_eq!(c.w, 7);
        assert_eq!(c.h, 3);
        assert_eq!(
            c.pixels(),
            &original[..],
            "cuatro giros no volvieron al origen"
        );
    }

    #[test]
    fn voltear_dos_veces_vuelve_al_origen() {
        let mut c = Canvas::new(5, 4);
        c.set(0, 0, Color32::RED);
        c.set(4, 3, Color32::BLUE);
        let original = c.pixels().to_vec();

        c.flip_horizontal();
        assert_ne!(c.pixels(), &original[..], "voltear no hizo nada");
        c.flip_horizontal();
        assert_eq!(
            c.pixels(),
            &original[..],
            "voltear horizontal no es su propio inverso"
        );

        c.flip_vertical();
        c.flip_vertical();
        assert_eq!(
            c.pixels(),
            &original[..],
            "voltear vertical no es su propio inverso"
        );
    }

    #[test]
    fn cambiar_el_tamano_se_deshace_y_se_rehace() {
        let mut c = Canvas::new(7, 3);
        c.begin_stroke();
        c.set(6, 2, Color32::RED);
        c.end_stroke();
        let original = c.pixels().to_vec();

        c.rotate(1);
        let girado = c.pixels().to_vec();
        c.resize_canvas(2, 2, Color32::WHITE);
        c.scale(5, 4);
        c.skew(30.0, 0.0, Color32::WHITE);

        for _ in 0..3 {
            c.undo();
        }
        assert_eq!((c.w, c.h), (3, 7));
        assert_eq!(c.pixels(), &girado[..]);
        c.undo();
        assert_eq!((c.w, c.h), (7, 3));
        assert_eq!(c.pixels(), &original[..]);
        c.undo();
        assert!(c.pixels().iter().all(|p| *p == Color32::WHITE));
        c.redo();
        c.redo();
        assert_eq!(c.pixels(), &girado[..], "rehacer el giro no fue exacto");
        assert_eq!(c.undo_bytes(), 4 + 7 * 3 * 4);
    }

    #[test]
    fn sesgar_en_los_dos_ejes_no_recorta() {
        for (x, y) in [(45.0, 45.0), (-45.0, 45.0), (45.0, -45.0), (-30.0, -30.0)] {
            let mut c = Canvas::new(40, 40);
            c.clear_region(Rect::new(0, 0, 40, 40), Color32::RED);
            c.skew(x, y, Color32::WHITE);
            assert_eq!((c.w, c.h), skewed_size(40, 40, x, y));
            let n = c.pixels().iter().filter(|p| **p == Color32::RED).count();
            assert!(n > 1520, "{x}/{y}: quedaron {n} de 1600 píxeles");
        }
    }

    #[test]
    fn un_lienzo_desmedido_no_entra() {
        assert!(fits(8000, 8000, 16384));
        assert!(!fits(16385, 1, 16384), "supera la textura");
        assert!(!fits(16384, 16384, 16384), "supera la memoria");
        let (w, h) = skewed_size(1152, 648, 89.0, 89.0);
        assert!(!fits(w, h, 16384));
    }

    fn con_capas() -> Canvas {
        let mut c = Canvas::new(4, 4);
        c.add_layer("a".into());
        c.begin_stroke();
        c.set(1, 1, Color32::RED);
        c.end_stroke();
        c
    }

    #[test]
    fn las_capas_se_componen_y_el_fondo_oculto_deja_transparente() {
        let mut c = con_capas();
        assert_eq!(c.flatten()[5], Color32::RED);
        assert_eq!(c.flatten()[0], Color32::WHITE);
        assert_eq!(c.hole(Color32::BLUE), Color32::TRANSPARENT);

        c.set_layer(1, "a".into(), true, 50);
        assert_eq!(c.flatten()[5], Color32::from_rgb(255, 127, 127));

        c.set_layer(0, String::new(), false, 100);
        assert_eq!(c.flatten()[0], Color32::TRANSPARENT);
        assert_eq!(c.visible_color(0, 0), None);
        assert_eq!(c.visible_color(1, 1), Some(Color32::RED));
        c.select_layer(0);
        assert_eq!(c.hole(Color32::BLUE), Color32::BLUE);
    }

    /// Cada operación con capas se deshace y se rehace entera.
    #[test]
    fn todo_lo_de_capas_se_deshace_y_se_rehace() {
        type Op = (&'static str, fn(&mut Canvas));
        let ops: [Op; 14] = [
            ("agregar", |c| c.add_layer("b".into())),
            ("duplicar", |c| c.duplicate_layer("b".into())),
            ("quitar", |c| c.remove_layer()),
            ("quitar el fondo", |c| {
                c.select_layer(0);
                c.remove_layer();
            }),
            ("bajar", |c| c.move_layer(false)),
            ("fundir", |c| c.merge_down()),
            ("ocultar", |c| c.set_layer(0, "z".into(), false, 30)),
            ("tamaño", |c| c.resize_canvas(6, 2, Color32::BLUE)),
            ("escalar", |c| c.scale(8, 6)),
            ("girar", |c| c.rotate(1)),
            ("reflejar", |c| c.flip_horizontal()),
            ("voltear", |c| c.flip_vertical()),
            ("sesgar", |c| c.skew(30.0, 0.0, Color32::BLUE)),
            ("recortar", |c| c.crop(Rect::new(1, 1, 2, 2))),
        ];
        for (nombre, op) in ops {
            let mut c = con_capas();
            let foto = |c: &Canvas| (c.w, c.h, c.layers_copy());
            let antes = foto(&c);
            op(&mut c);
            let despues = foto(&c);
            assert_ne!(antes, despues, "{nombre} no hizo nada");
            c.undo();
            assert_eq!(foto(&c), antes, "deshacer {nombre}");
            c.redo();
            assert_eq!(foto(&c), despues, "rehacer {nombre}");
            c.undo();
            c.undo();
            assert_eq!(c.flatten(), vec![Color32::WHITE; 16], "{nombre}");
            c.undo();
            assert_eq!((c.layers().len(), c.undo_len()), (1, 0), "{nombre}");
            assert_eq!(c.undo_bytes(), 0, "{nombre}: cuenta de memoria");
        }
    }

    #[test]
    fn fundir_no_cambia_lo_que_se_ve() {
        let mut c = con_capas();
        c.set_layer(1, "a".into(), true, 40);
        let antes = c.flatten();
        c.merge_down();
        assert_eq!(c.layers().len(), 1);
        assert_eq!(c.flatten(), antes);
    }

    #[test]
    fn deshacer_un_trazo_vuelve_a_su_capa() {
        let mut c = con_capas();
        c.select_layer(0);
        c.undo();
        assert_eq!(c.active(), 1);
        assert_eq!(c.flatten(), vec![Color32::WHITE; 16]);
    }
}
