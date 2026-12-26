<p align="center">
  <img src="assets/icons/lienzo.png" width="96" alt="Logo de Lienzo">
</p>

<h1 align="center">Lienzo</h1>

<p align="center">
  <strong>Una alternativa clásica a Paint</strong> para Windows, macOS y Linux.<br>
  Herramientas conocidas, transparencia real, capas y 20 temas, incluidos los clásicos de Windows.
</p>

<p align="center">
  <a href="https://github.com/poncho-ajmv/Lienzo/releases/latest">Descargar la versión más reciente</a> ·
  <a href="https://poncho-ajmv.github.io/Lienzo/es/">Sitio del proyecto</a> ·
  <a href="README.md">Read in English</a>
</p>

<p align="center">
  <img src="assets/screenshots/lienzo-principal.png" width="1000" alt="Lienzo con el tema de Windows 10 y el área de dibujo abierta">
</p>

<p align="center"><strong>Libre y de código abierto · Licencia MIT · Versiones nativas de escritorio</strong></p>

> **Versión 0.2.2:** hay descargas para Windows, macOS y Linux. Se probó en
> Windows y macOS; los paquetes de Linux compilan, pero falta validarlos en una
> distribución de escritorio real. Los instaladores no tienen firma comercial
> y podrían mostrar un aviso de seguridad al abrirlos por primera vez. Consultá
> los [requisitos](#requisitos) y las [descargas](#descargas-e-instalación).

---

Lienzo comenzó como una alternativa personal a depender del editor de imágenes
de un solo sistema operativo. Conserva el estilo sencillo de Paint y suma temas
inspirados en Windows XP, 7, 10 y 11, GNOME, KDE, macOS y estilos propios.

```sh
cargo test    # el motor, sin ventana
cargo run     # la aplicación
```

---

## Requisitos

| Qué | Versión | Por qué |
|---|---|---|
| Rust | **1.95 o superior** | Es lo que pide egui 0.36 en su `rust-version` |
| macOS | 11 o superior, Apple Silicon | Compilado y probado en ARM64 |
| Windows | 10 u 11, x86_64 | Compilado y probado en Windows x86_64 |
| Linux | x86_64, glibc 2.35+, X11 o Wayland | Compilado; falta validarlo en una distribución real |

No hay base de datos, ni servidor, ni variables de entorno. Nada que configurar.

## Descargas e instalación

El [sitio oficial de Lienzo](https://poncho-ajmv.github.io/Lienzo/) presenta el proyecto,
todos sus temas y accesos directos a las descargas. Los binarios se publican en
[GitHub Releases](https://github.com/poncho-ajmv/lienzo/releases).

| Sistema | Portable | Instalación en el sistema |
|---|---|---|
| macOS Apple Silicon | ZIP con `Lienzo.app` | DMG: arrastrar Lienzo a Aplicaciones |
| Windows x86_64 | ZIP con `Lienzo.exe` | `Setup.exe`, con accesos directos y desinstalador |
| Linux x86_64 | AppImage | Paquete DEB para Debian y Ubuntu |

Los binarios todavía no tienen firma comercial. macOS Gatekeeper y Windows
SmartScreen pueden mostrar una advertencia la primera vez que se abren.

Un push a `main` que cambie la versión de `Cargo.toml` activa
`.github/workflows/release.yml`. El flujo primero valida el código; si esa
versión todavía no tiene tag, compila los tres sistemas, crea los seis paquetes,
publica el tag y el release con `SHA256SUMS.txt`. No hace falta crear un tag
manualmente.

## Compilar desde el código

```sh
git clone https://github.com/poncho-ajmv/lienzo.git
cd lienzo
cargo run --release
```

La primera compilación baja y compila egui entero: tarda unos minutos y ocupa
~2 GB en `target/`. Las siguientes son de segundos.

## Uso

La aplicación abre con un lienzo de 1152 × 648 y el lápiz en la mano. Las
herramientas están en la cinta de arriba —o en el riel lateral, o en la consola
flotante, según el tema— y el grosor también en la barra de abajo.

| Atajo | Qué hace |
|---|---|
| `Cmd/Ctrl + N` · `O` · `S` | Nuevo · Abrir · Guardar |
| `Cmd/Ctrl + Shift + S` | Guardar como |
| `Cmd/Ctrl + Z` · `Y` | Deshacer · Rehacer |
| `Cmd/Ctrl + X` · `C` · `V` | Cortar · Copiar · Pegar |
| `Cmd/Ctrl + A` | Seleccionar todo |
| `Cmd/Ctrl + W` | Cambiar tamaño y sesgar |
| `Cmd/Ctrl + E` | Propiedades del lienzo |
| `Cmd/Ctrl + Shift + I` | Invertir colores |
| `Cmd/Ctrl + +` · `−` · `0` | Acercar · Alejar · Tamaño real |
| `Cmd/Ctrl + rueda` | Acercar · Alejar sobre el lienzo |
| `Supr` / `Retroceso` | Borrar la selección |
| `Esc` | Cerrar lo que esté abierto |

El tema, el idioma y los colores se eligen en **Archivo → Configuración** y se
guardan solos para la próxima vez.

### Selección y reflejo

Para girar la selección, arrastrá el tirador redondo que aparece arriba, o
adentro si arriba no hay lugar. Con `Shift` gira de 15° en 15°.

Después de seleccionar o pegar una imagen, arrastrá cualquier manija a través
del borde opuesto para reflejar la selección sobre ese eje. Al cruzar el borde
de regreso recupera su orientación original. **Imagen → Voltear horizontal o
verticalmente** actúa sobre la selección activa; sin selección transforma todo
el lienzo.

### Capas y transparencia

El panel de capas se abre con el botón **Capas** de la barra de estado o desde
**Ver → Capas**. Se pueden agregar, duplicar, ordenar, unir, ocultar, renombrar
y hacer translúcidas. Las herramientas pintan siempre en la capa elegida.

- Las imágenes transparentes conservan su transparencia. En el fondo, borrar
  deja el Color 2; en las demás capas deja un hueco. Para guardar un PNG
  transparente, ocultá o borrá el fondo.
- PNG, WebP, TIFF, TGA, GIF e ICO guardan la transparencia. JPEG, BMP y PPM se
  guardan sobre blanco.
- Sólo un archivo `.lienzo` conserva las capas. Los demás guardan lo que se ve.

### Abrir archivos y recuperar dibujos

Soltá una imagen sobre la ventana, usá **Abrir con** en Windows y Linux, o
ejecutá `lienzo foto.png`. Mientras haya cambios sin guardar, Lienzo hace una
copia cada 15 segundos; si se cierra de golpe, ofrece recuperarla. La copia se
borra al guardar o al elegir no hacerlo.

### Vista y zoom

El porcentaje de la barra de estado se puede editar directamente entre **12,5 %**
y **800 %**. Los botones `−` y `+`, la lupa y los atajos usan el salto visible
en el botón `±25 %`; al abrirlo, el valor se puede escribir con el teclado o
ajustar con `− / +`. `Esc` o un clic fuera cierran el panel; Backspace y
`Cmd/Ctrl+A` permanecen dentro del campo. El paso se guarda en las preferencias.
La rueda con `Cmd/Ctrl` también cambia el zoom sobre el área de trabajo.

Desde **Ver → Solo lienzo** se ocultan temporalmente la cinta, las barras y la
miniatura para concentrarse en el dibujo. `Esc` restaura la interfaz. Esta vista
es independiente de pantalla completa. Al pasar el puntero por los tres
tiradores de tamaño del lienzo, el cursor indica si el cambio será horizontal,
vertical o diagonal.

## Apariencia y temas

Lienzo adapta tanto los colores como la distribución de sus herramientas. Esta
es la aplicación con el tema Windows 10:

[![Lienzo con el tema Windows 10](assets/screenshots/lienzo-principal.png)](assets/screenshots/lienzo-principal.png)

Incluye **20 temas en 10 familias**, cada una con variante clara y oscura. La
galería reúne capturas de la aplicación real y separa ambos modos para que cada
interfaz pueda verse con claridad. Hacé clic en una imagen para ampliarla.

### Temas claros

[![Los 10 temas claros de Lienzo](assets/screenshots/temas-claros.png)](assets/screenshots/temas-claros.png)

### Temas oscuros

[![Los 10 temas oscuros de Lienzo](assets/screenshots/temas-oscuros.png)](assets/screenshots/temas-oscuros.png)

## Arquitectura — modelo C4

### Nivel 1 · Contexto

```mermaid
C4Context
  title Nivel 1 - Contexto - Lienzo

  Person(persona, "Quien dibuja", "Abre imágenes las edita y las guarda")
  System(lienzo, "Lienzo", "Editor de imágenes de escritorio. Un ejecutable nativo")

  System_Ext(archivos, "Sistema de archivos", "PNG JPEG WebP BMP GIF TIFF ICO TGA PPM")
  System_Ext(portapapeles, "Portapapeles del sistema", "Imágenes en los dos sentidos")
  System_Ext(gpu, "GPU", "OpenGL vía glow")

  Rel(persona, lienzo, "Dibuja con el mouse y el teclado")
  Rel(lienzo, archivos, "Abre y guarda", "image-rs")
  Rel(lienzo, portapapeles, "Copia y pega", "arboard")
  Rel(lienzo, gpu, "Sube la región sucia", "textura")
```

No hay nivel 2. Un contenedor en C4 es una pieza que se despliega y ejecuta por
separado, y acá hay **una sola**: el ejecutable. Los temas de fábrica y los
idiomas van embebidos con `include_str!`; sólo los temas personalizados se leen
de `themes/` al arrancar. Tampoco son contenedores. Dibujar un nivel 2 con una
caja adentro no diría nada que no diga el nivel 1.

### Nivel 3 · Componentes

Cada caja es un archivo real de `src/`.

```mermaid
C4Component
  title Nivel 3 - Componentes - el ejecutable

  Person(persona, "Quien dibuja", "")
  System_Ext(archivos, "Sistema de archivos", "")

  Container_Boundary(app, "Lienzo") {
    Component(main, "Aplicación", "src/main.rs", "Ventana teclado archivos portapapeles y diálogos")
    Component(ui, "Chromes", "src/ui.rs", "Los ocho armados de pantalla y todos los iconos")
    Component(theme, "Temas", "src/theme.rs", "Veinte temas de tokens JSON a egui::Style")
    Component(lang, "Idiomas", "src/lang.rs", "Diez tablas de traducción")
    Component(text, "Texto", "src/text.rs", "Pasa las letras de la fuente al lienzo")
    Component(doc, "Documento", "src/doc.rs", "Herramientas selección y arrastres")
    Component(shapes, "Formas", "src/shapes.rs", "Setenta y tres formas y nueve pinceles")
    Component(canvas, "Lienzo", "src/canvas.rs", "Capas e historial por rectángulos")
    Component(project, "Proyecto", "src/project.rs", "El archivo .lienzo y las copias de recuperación")
  }

  Rel(persona, main, "Usa")
  Rel(main, archivos, "Abre y guarda")
  Rel(main, ui, "Le pide la pantalla y recibe comandos")
  Rel(ui, theme, "Lee los tokens")
  Rel(ui, lang, "Traduce cada texto")
  Rel(main, doc, "Le pasa el puntero y las teclas")
  Rel(text, canvas, "Rasteriza encima")
  Rel(doc, shapes, "Dibuja con")
  Rel(doc, canvas, "Escribe píxeles")
  Rel(shapes, canvas, "Escribe píxeles")
```

**La frontera está entre `doc` y `main`.** `canvas`, `shapes` y `doc` no saben
que egui existe: dependen sólo de `ecolor` para el tipo de color. Por eso las
pruebas del núcleo corren sin ventana, sin GPU y sin bucle de eventos. Todo lo
que toque egui vive del otro lado.

## Decisiones que valen la pena contar

**El historial guarda rectángulos, no lienzos.** Una foto completa de un lienzo
de 1152 × 648 pesa 2,9 MB; cincuenta son 145 MB, y eso antes de abrir nada
grande. Lienzo copia el lienzo una vez a un buffer reutilizado al empezar el
trazo y se queda **sólo con la región que el trazo tocó** — unos 50 KB para un
trazo normal de lápiz, 56 veces menos. El presupuesto se mide en bytes y no en
pasos, así que los trazos chicos compran miles de niveles de deshacer y las
operaciones de lienzo entero se degradan de a poco.

**El mismo rectángulo maneja la GPU.** Sólo la región sucia se sube a la
textura. No es una optimización sino un requisito: una subida completa asigna
una textura nueva en cada llamada.

**La interfaz no depende de imágenes.** Cada forma dibuja su icono de la galería
con la misma lista de puntos con la que dibuja en el lienzo, y los iconos de
herramienta son trazos vectoriales que toman el color del tema. Sólo el icono
nativo de la aplicación usa la imagen oficial y se exporta como ICNS, ICO o PNG
según el sistema.

**Los temas son datos, los armados son código.** Un tema elige entre ocho
*chromes*, y un chrome es una función de Rust. egui no tiene layout por datos
([issue #4378](https://github.com/emilk/egui/issues/4378)), así que podés
escribir un tema de Windows 2000 reusando el chrome de XP, pero no podés
inventar un armado nuevo desde un archivo.

## Estructura del proyecto

```
src/            los módulos del diagrama de arriba
assets/         logo oficial y capturas públicas
themes/         veinte temas en diez familias, uno claro y uno oscuro cada una
lang/           diez tablas de idioma. es.json va vacío a propósito
docs/           la página, publicada con GitHub Pages
mockups/        los bocetos HTML con los que se validó cada rediseño
packaging/      metadatos e iconos nativos de los instaladores
ESTADO.md       la bitácora: qué se revisó, qué se corrigió, qué falta
target/         no viene en el repo. Lo crea cargo
dist/           artefactos locales de release; Git los ignora
```

## Temas

Un tema es un JSON con unos treinta tokens con nombre. Lo que dejes afuera lo
hereda del Windows 10 de fábrica, así que uno que funcione puede tener tres
líneas:

```json
{ "name": "Mi tema", "chrome": "palette", "accent": "#ff0000" }
```

Los ocho chromes:

| Chrome | Lo usan |
|---|---|
| `ribbon` | Windows 7, 10 y 11 |
| `palette` | Windows XP |
| `mac` | macOS |
| `gnome` · `kde` | Linux |
| `studio` | Lienzo |
| `neon` | 2077 |
| `holo` | SW |

Cada tema declara su pareja del modo contrario en el campo `pair`: al cambiar
entre claro y oscuro, Lienzo salta a la variante de la misma familia en vez de
al tema de al lado. Un test verifica que la pareja sea de ida y de vuelta.

Para agregar uno de fábrica: poné el JSON en `themes/`, sumá la línea en
`BUILTIN` de `src/theme.rs` y recompilá. También podés dejar un JSON adicional
en `themes/`: se carga al arrancar sin recompilar, siempre que su nombre no
duplique uno embebido. En la app instalada, esa carpeta va
dentro de la de datos: `%APPDATA%\Lienzo\data\themes` en Windows,
`~/Library/Application Support/Lienzo/themes` en macOS y
`~/.local/share/lienzo/themes` en Linux.

## Idiomas

Diez: español, inglés, portugués, francés, alemán, italiano, ruso, polaco,
turco y neerlandés. Son los que la fuente que trae egui puede dibujar; con chino
o hindi saldrían cuadraditos vacíos.

Las claves son **la cadena en español**, así que lo que falte por traducir cae
al original en vez de mostrar una clave técnica. Los setenta y tres nombres de
forma todavía caen así.

## Comprobar que funciona

```sh
cargo test
```

Cubren el motor y regresiones de interacción: que deshacer sea exacto, que el
relleno respete los bordes, que ninguna forma se salga de su caja ni se cruce a
sí misma, que estirar una selección y devolverla al tamaño de antes dé la imagen
de antes, que cruzar una manija refleje la selección y volver a cruzarla restaure
su orientación, que todos los temas parseen, que ninguna traducción quede en
blanco, que el zoom permanezca en su rango seguro y que los tiradores muestren
el cursor correcto.

## Estado del proyecto

**Funciona**

Las nueve herramientas, los nueve pinceles, las setenta y tres formas, deshacer
y rehacer, selección rectangular y libre con estirado por las ocho manijas y
un contorno que sigue el lazo, reflejo horizontal y vertical directo, texto con
fuentes de verdad, capas y transparencia, abrir y guardar en nueve
formatos de imagen y en proyectos `.lienzo`, recuperación tras un cierre, impresión y vista previa
nativas, portapapeles en los dos sentidos, veinte temas, diez idiomas, zoom
configurable de 12,5 % a 800 %, vista Solo lienzo y todo eso guardado entre
sesiones.

**Falta**

| Qué | Cómo está |
|---|---|
| Firma comercial | Los instaladores funcionan, pero no hay certificados de Apple y Microsoft |
| Linux | Compila para x86_64; falta probarlo en una distribución real |

## Seguridad

Reportá las vulnerabilidades de forma privada mediante
[GitHub Security Advisories](https://github.com/poncho-ajmv/Lienzo/security/advisories/new).
No publiques una vulnerabilidad sin corregir en un issue. La
[política de seguridad](.github/SECURITY.md) detalla las versiones soportadas y
los tiempos de respuesta.

## Licencia

MIT — poncho-ajmv.
