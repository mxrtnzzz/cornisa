# Cornisa

Barra flotante de cristal para Windows 11, en Rust nativo (sin WebView). Toma la idea de
[Lucent Obsidian](https://github.com/Ayoub-Yone/Lucent-Obsidian) sin copiar su código ni sus recursos, y el
aspecto «cristal líquido» de Luces.

![La barra de Cornisa](docs/barra.png)

Una barra en cada pantalla que sustituye a la taskbar de Windows: apps fijadas y abiertas,
miniaturas, menú Inicio y buscador, widgets, bandeja, red, volumen y calendario.

## Descargar

Baja `cornisa-setup-0.2.0.exe` de la [última versión](https://github.com/mxrtnzzz/cornisa/releases/latest) y ábrelo. Instala
Cornisa solo para tu usuario, sin permisos de administrador. Windows SmartScreen puede avisar porque el instalador no
está firmado: pulsa *Más información* y *Ejecutar de todas formas*.

## Recuperar la taskbar de Windows

- **`Ctrl + Alt + Mayús + R`** la devuelve siempre, aunque la barra esté colgada.
- Vuelve sola si Cornisa se cierra, falla, la finalizas desde el Administrador de tareas o deja de responder (unos 10 s).
- Si alguien finaliza a la vez `cornisa.exe` y `cornisa-guardian.exe`, no queda quien la restaure. Haz doble clic en
  `cornisa-guardian.exe`, vuelve a abrir Cornisa o reinicia el Explorador de Windows.

Si otro programa ya usa ese atajo, Cornisa avisa y no oculta la taskbar.

## Compilar

Requisitos: Rust estable (MSVC) y las Build Tools de Visual Studio 2022 con el SDK de Windows 11.

```powershell
cargo test --workspace
cargo build --release
.\target\release\cornisa.exe
```

Con la variable de entorno `CORNISA_TEST_LAPTOP` finge ser un portátil, con batería, redes y dispositivos inventados.

El instalador se crea en `dist` con:

```powershell
powershell -ExecutionPolicy Bypass -File tools\instalador.ps1
```

Si existe `..\cornisa-files` con Files compilado (`cargo build --release -p rf-app --bin rustyfiles --bin directlook`),
el instalador lo lleva dentro. La variable `CORNISA_FILES_TARGET` indica otra carpeta `target\release`.

## Files

El explorador de archivos de Cornisa. Es una copia modificada de [RustyFiles](https://github.com/gelenmedya/rustyfiles)
(licencia MIT, de Özer Güzel) que vive en su propio repositorio, `cornisa-files`. Cambios:

- Se llama Files y lleva un icono propio: una carpeta de cristal con la píldora de la barra.
- El tema *Cornisa* viene dentro y es el de serie: cristal casi negro, texto blanco y el cristal líquido HyperGlass, con los valores de la barra.
- Sigue el cristal de la barra: color, relleno, suavidad, refracción y estilo salen de tu configuración de Cornisa y cambian
  en cuanto mueves sus controles.
- Sin las páginas del Dock ni del escritorio de RustyFiles: de eso ya se encarga Cornisa.
- Cuatro órdenes para el instalador de Cornisa: `--cornisa-default`, `--cornisa-explorer`, `--cornisa-is-default` y
  `--cornisa-uninstall`.

Al instalar se elige si abre las carpetas, Win + E, *Este equipo* y la Papelera en lugar del Explorador. Al desinstalar
Cornisa, las carpetas vuelven al Explorador.

## Uso

- **Botón Inicio o tecla Windows:** menú con tus apps fijadas, lo reciente y todas las apps. Escribe para buscar
  aplicaciones, ajustes de Windows y archivos. Flechas, Intro y Escape funcionan; clic derecho sobre una app para fijarla
  o abrirla como administrador.
- **Alt + Tab:** todas las ventanas con su imagen en vivo. Flechas, rueda o ratón para elegir; Supr o la X cierra una;
  Escape cancela. Un toque rápido cambia de ventana sin enseñar nada.
- **Win + N o clic en el reloj:** notificaciones por aplicación, con el calendario debajo.
- **Win + A:** red, volumen y salida de sonido.
- **Win + X o clic derecho en el botón Inicio:** terminal, administrador de tareas, dispositivos, discos, ejecutar…
- **Win + 1, 2, 3… 0:** la app que está en ese lugar de la barra. La abre, trae su ventana o la minimiza; si tiene varias, cada
  pulsación pasa a la siguiente. Con Mayús, abre otra ventana.
- **Win + V:** lo que has copiado; Intro o un clic lo pega donde estabas. Usa el historial de Windows, que tiene que
  estar activado en sus ajustes.
- **Teclas de volumen:** muestran el nivel en la barra en vez del aviso de Windows.
- Cada uno se devuelve a Windows en *Ajustes…* › *Menús de Windows*. Las demás
  combinaciones siguen siendo de Windows. Sobre un juego a pantalla completa, las teclas de volumen también; y si la
  ventana activa es de administrador, todas, porque Windows no deja ver sus teclas.
- **Botón Buscar:** lo mismo, directo a la búsqueda.
- **Clic** en un icono: abre la app; si tiene una ventana, la trae al frente o la minimiza; si tiene varias, muestra sus
  miniaturas para elegir.
- **Clic con la rueda:** abre otra ventana de la app.
- **Ratón encima:** miniaturas en vivo de sus ventanas, cada una con su botón de cerrar.
- **Clic derecho en un icono:** sus archivos recientes y sus tareas (*Nueva ventana privada*…), los mismos que enseña la
  barra de Windows; en el Explorador, Descargas, Escritorio, tus carpetas ancladas y 3 archivos recientes. Y abrir otra ventana, fijar o desfijar, y cerrar.
- **Clic derecho en el reloj o en un hueco:** difuminado del cristal, ocultar la barra de Windows, ocultar Cornisa
  automáticamente (reaparece al llevar el ratón al borde), *Ajustes…* y salir.
- **Ajustes…:** posición, tamaño, cristal, widgets, botones y menús. Cada cambio se ve al momento y se guarda solo. La
  ventana se mueve arrastrándola por arriba y se puede usar con el teclado (Tab, flechas, Espacio, Escape).
- **Rueda sobre un icono:** sube o baja el volumen solo de esa app.
- **Arrastrar un icono:** cambia el orden. El de las apps fijadas se guarda.
- **Llevar un archivo sobre un icono:** tras medio segundo, la ventana de esa app sale al frente para que lo sueltes dentro. Si
  tiene varias, salen sus miniaturas: déjalo un momento sobre la que quieras. Vale también para texto o imágenes.
- **Un icono iluminado en naranja:** una ventana de esa app te reclama, por ejemplo por un mensaje nuevo. Un clic te lleva a
  ella, aunque haya varias, y la luz se apaga al abrirla. Si la barra está oculta automáticamente, se asoma unos segundos.
- Los puntos bajo un icono indican una ventana o varias; se atenúan si están todas minimizadas.
- **Widget de música:** lo que suene en cualquier reproductor o navegador que Windows reconozca. Con el ratón encima
  salen los controles; un clic en la carátula abre el panel, y la rueda cambia solo su volumen.
- **Widgets de CPU, GPU y RAM:** clic para abrir el Administrador de tareas.
- **Elegir widgets:** en *Ajustes…* › *Widgets*. Se reordenan arrastrándolos en la barra.
- **Widgets en el escritorio:** en *Ajustes…* › *Escritorio*: reloj, tiempo, calendario, CPU/GPU/RAM, música, papelera y los
  juegos de Steam, Epic y Riot. En *Bibliotecas* creas grupos de apps; se llenan desde Inicio, con clic derecho. Clic derecho
  en un widget enseña la rejilla para colocarlos. En el de música, la rueda cambia el volumen del reproductor. El tiempo se
  consulta en Open-Meteo, con la ciudad que escribas.
- **Varias pantallas:** en *Ajustes…* › *Pantallas* (aparece con dos o más), *Una barra en cada pantalla* y *Solo las
  ventanas de su pantalla*.
- **Flecha:** iconos de la bandeja de otros programas, con sus propios clics y menús.
- **Red, volumen y batería:** abren los controles rápidos (conexión, volumen, salida de sonido y, si el PC los tiene,
  Wi-Fi, Bluetooth, batería y brillo de la pantalla). La flecha de *Wi-Fi* enseña las redes cercanas y la de *Bluetooth*, los dispositivos
  vinculados; un clic los conecta o desconecta. La contraseña de una red nueva la pide Windows, y de los dispositivos
  Bluetooth solo se conectan desde aquí los de sonido. Para ver las redes, Windows puede pedir que actives la ubicación.
  La batería y el brillo solo salen en portátiles; el de un monitor aparte se cambia con sus botones. La rueda sobre el altavoz cambia el volumen general.
- **Calendario:** la rueda cambia de mes y un clic en el título vuelve al actual.
- La barra se oculta sola delante de juegos y vídeos a pantalla completa. La tecla Windows abre Inicio encima del juego, y
  la barra se ve mientras esté abierto.

## Configuración

Se cambia en *Ajustes…* y se guarda en `%APPDATA%\Cornisa\config.json`, que también se puede editar a mano. Lo que falte usa el valor por defecto. Se lee al arrancar.

Lo que falla se apunta en `cornisa.log`, en la misma carpeta. Los dos se abren desde *Ajustes…* › *General*, donde también
sale la versión.

```json
{
  "height": 56,
  "margin": 8,
  "hide_taskbar": true,
  "autohide": false,
  "bars": "all",
  "windows": "all",
  "widgets": ["music", "cpu", "gpu", "ram"],
  "edge": "bottom",
  "align": "center",
  "start_button": true,
  "search_button": true,
  "win_key": true,
  "menus": { "quick": true, "notices": true, "tools": true, "clipboard": true, "switcher": true, "volume": true, "numbers": true },
  "glass": { "style": "liquid", "tint": "#7c7c80", "fill": 0.36, "shine": 0.85, "refraction": 70, "blur": 4 }
}
```

`bars` puede ser `all` o `primary` (solo la pantalla principal); `windows`, `all` u `own` (cada barra, las ventanas de su
pantalla). `widgets` lista los activos, en orden. `edge` es `bottom` o `top`; `align`, `left`, `center` o
`right`; `height` va de 44 a 76 y agranda todo en proporción.

Las apps fijadas se guardan ahí mismo, en `pinned`. Si editas el archivo a mano, cierra antes Cornisa.

`tint` es el color del cristal y `fill`, cuánto se nota (0 = transparente). `style` puede ser `liquid` (refracción en los bordes), `frosted` (solo desenfoque) o `flat` (casi opaco, lo más ligero).

## Cómo funciona el cristal

- **Solo el fondo de pantalla detrás:** la barra lee la imagen del fondo, la desenfoca y la refracta en los bordes. Se
  calcula una vez y no captura la pantalla.
- **Un fondo animado (Wallpaper Engine):** hace lo mismo con el fondo en movimiento. Para ello captura solo la ventana del
  escritorio, nunca la pantalla ni otros programas, y la imagen no sale de la tarjeta gráfica. Windows avisa de cada
  cambio (30 por segundo como mucho), así que un fondo en pausa no gasta nada.
- **Una ventana detrás:** usa el desenfoque en vivo de Windows, para que el texto se siga leyendo.

## Consumo

Todo funciona con avisos de Windows, salvo dos cosas para las que no existen: el uso de CPU, GPU y RAM se lee cada 2
segundos, solo mientras esos widgets están a la vista, y el guardián comprueba cada 4 que la barra responde.

## Piezas sin API oficial

Windows no ofrece una vía oficial para tres cosas que Cornisa necesita. Una
actualización de Windows podría romperlas; en ese caso deja de funcionar solo esa pieza.

- **Bandeja:** Cornisa recibe los avisos con los que los programas crean sus iconos y los reenvía al Explorador, cuya
  bandeja sigue completa. Los programas abiertos antes que Cornisa pueden no aparecer hasta que cambien su icono o se
  reinicien, y los que se ejecutan como administrador pueden no responder a los clics.
- **Tecla Windows, Alt+Tab y los demás atajos:** hace falta un gancho de teclado, que solo busca esas combinaciones. No
  guarda ni envía ninguna tecla. Algún antivirus podría avisar de él; se puede desactivar.
- **Cambiar la salida de sonido:** usa la misma interfaz interna que el panel de sonido de Windows.

## Instalar y desinstalar

**Instalar o actualizar:** abre `cornisa-setup-<versión>.exe`. Se instala solo para ti en `%LOCALAPPDATA%\Programs\Cornisa`,
sin permisos de administrador, y crea *Cornisa* y *Desinstalar Cornisa* en el menú Inicio. Si ya estaba, la actualiza y
conserva tus ajustes. El archivo no lleva firma digital: en otro PC, Windows puede avisar de que no conoce al editor.

**Desinstalar:** *Desinstalar Cornisa*, en el menú Inicio. Devuelve la barra de Windows y borra el programa, los accesos
directos, la tarea y, si lo dejas marcado, tus ajustes. Como no se apunta en el registro, Cornisa no sale en *Aplicaciones
instaladas* de Windows.

`--quiet` instala sin preguntar; `desinstalar.exe --quiet`, en la carpeta del programa, lo quita todo, ajustes incluidos.

**Iniciar con Windows:** se elige al instalar y en *Ajustes…* › *General*. Es una tarea del Programador de tareas, *Cornisa
<tu usuario>*, que abre Cornisa al iniciar sesión. La carpeta Inicio sería más sencilla, pero Windows la deja para el final
y la barra tardaba más de medio minuto. Al apagar el interruptor o desinstalar, la tarea se borra.

**Sin instalar:** `cornisa.exe` y `cornisa-guardian.exe` juntos en cualquier carpeta también funcionan. Para quitarlos,
apaga *Iniciar con Windows*, sal de Cornisa y borra los dos y `%APPDATA%\Cornisa`.

No modifica archivos del sistema ni escribe directamente en el registro. Hay tres excepciones indirectas. Si Files
abre las carpetas, él mismo lo apunta en `HKEY_CURRENT_USER\Software\Classes`, y lo borra al desinstalar. Si inicia con
Windows, Windows guarda la tarea en su carpeta de tareas y en el registro. Y con *Ocultar Cornisa automáticamente* activa el ajuste de Windows «Ocultar automáticamente la barra de tareas», que el Explorador guarda en
el registro. El valor original se anota antes en `%APPDATA%\Cornisa\taskbar-original.txt` y se restaura al salir.

## Estructura

| Carpeta | Contenido |
|---|---|
| `crates/config` | Configuración en JSON |
| `crates/shell` | Ventanas, aplicaciones, iconos, miniaturas, bandeja, sonido, red, reserva de espacio y fondo |
| `crates/bar` | Ventana, animaciones y dibujo (`cornisa.exe`) |
| `crates/guardian` | Oculta la taskbar y garantiza que vuelva (`cornisa-guardian.exe`) |
| `crates/setup` | Instalador y desinstalador, que también llevan Files |
| `assets`, `tools` | Icono, el guion que lo dibuja y el que crea el instalador |

## Licencia

A tu elección, [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE).
