# RustPowerToys

Funciones de **Microsoft PowerToys** reescritas en **Rust** nativo para Windows (Win32 + GDI/SDF antialiased), ligeras y rápidas.

> **v0.8.2** — Ejecutable principal de **~1.1 MB** e instalador autónomo de **~1.4 MB** (instancia única, inicio silencioso en bandeja, conserva tus configuraciones al actualizar y avisa si hay nuevas versiones en GitHub).

## Herramientas incluidas

| Herramienta | Atajo | Descripción |
| :--- | :--- | :--- |
| **Acceso rápido** | `Ctrl + Shift + Q` | Panel flotante en la esquina inferior derecha del monitor principal con tarjetas reordenables mediante arrastrar y soltar, selector de tema claro/oscuro y acento de Windows, cierre al hacer clic fuera (incluyendo barra de tareas) y animación *fade in/out*. |
| **FancyZones** | `Ctrl + Shift + Z` | Editor de zonas por monitor con presets (`Ninguna`, `3 Columnas`, `2 Filas`, `2 × 2`, `Prioritario`, `1 + 2`, `Personalizado`), **zonas flotantes** (`+ Flotante`) superpuestas y movibles con el mouse, división en rejilla, plantillas paramétricas, memoria de zonas por aplicación (`WM_DISPLAYCHANGE`), **Hover Max** (menú estilo Windows 11 al pasar el mouse por el botón de maximizar en apps clásicas y con barra personalizada), redimensionado con asas laterales y esquinas, edición en píxeles, margen para dock/barra inferior y atajo configurable para arrastrar (predeterminado `Shift + Arrastrar`). |
| **Selector de colores** | `Ctrl + Shift + C` | Muestreador rápido sin ocultar la barra de tareas ni el dock, historial de colores y editor con conversiones (`HEX`, `RGB`, `HSL`) y paleta de tonos. |
| **Regla de pantalla** | `Ctrl + Shift + M` | Regla fluida multimonitor con detección de bordes por gradiente local y modos de medición. |
| **Always on Top** | `Ctrl + Shift + T` | Fija ventanas en primer plano con anillo redondeado SDF y borde con acento de Windows personalizable (color, grosor, opacidad), atajo editable con captura en tiempo real y control de opacidad. |
| **Admin. de teclado** | `Ctrl + Shift + K` | Motor precompilado con remapeo de teclas, **reglas por aplicación**, **acordes**, envío de **texto Unicode**, desactivar tecla, toggle individual, búsqueda/filtros, modal de edición y **probador de teclado** integrado. |
| **CapsLock Indicator** | `Ctrl + Shift + L` | Indicador OSD para Mayús, Bloq Núm y Bloq Despl con opción de modo persistente, **fade in/out**, tamaño y fuente configurables, selectores RGB y textos editables con cursor. |

## Capturas

### Acceso rápido y Bandeja del sistema

<p align="center">
  <img src="assets/screenshots/quick_access_v080.png" alt="Acceso rápido" width="460" />
  &nbsp;&nbsp;
  <img src="assets/screenshots/tray_menu_v080.png" alt="Menú de bandeja del sistema" width="280" />
</p>

### FancyZones (Editor por monitor y zonas flotantes)

<p align="center">
  <img src="assets/screenshots/fancyzones_v080.png" alt="Editor de FancyZones" width="820" />
</p>

### Always on Top y CapsLock Indicator

<p align="center">
  <img src="assets/screenshots/always_on_top_v080.png" alt="Always on Top" width="400" />
  &nbsp;&nbsp;
  <img src="assets/screenshots/caps_indicator_v080.png" alt="CapsLock Indicator" width="400" />
</p>

### Administrador de teclado (Remapeos, Macros y Tester)

<p align="center">
  <img src="assets/screenshots/keyboard_manager_v080.png" alt="Administrador de teclado" width="760" />
</p>

## Instalación

1. Ve a la sección de [**Releases**](https://github.com/jhonnyzl/RustPowerToys/releases/latest).
2. Descarga **`RustPowerToys-setup.exe`** (instalador recomendado) o **`RustPowerToys.exe`** (portable).
3. El instalador:
   - Instala en `%LOCALAPPDATA%\RustPowerToys`.
   - Configura inicio automático con Windows (activado por defecto, opcional).
   - Registra accesos directos y entrada en **Aplicaciones y características** de Windows (con desinstalador integrado).
   - Reemplaza versiones anteriores **sin borrar** `%APPDATA%\RustPowerToys\config.json`.

## Bandeja del sistema

- **Clic izquierdo**: abre/cierra el panel de Acceso rápido.
- **Clic derecho**: menú contextual Fluent con versión, accesos directos, **`Buscar actualizaciones`** (cambia a **`¡Actualizar a vX.Y.Z!`** en verde cuando detecta un nuevo release en GitHub y descarga/ejecuta el instalador con un clic) y opción **Iniciar con Windows** (mantiene el menú abierto al alternar).

## Compilar desde código fuente

Requisitos: Rust (`cargo`) en Windows.

```powershell
# Ejecutar pruebas
cargo test

# Compilar ambos binarios (release) en target\release\RustPowerToys
.\build-release.ps1
```

Los ejecutables generados quedan en:
- `target\release\RustPowerToys\RustPowerToys.exe`
- `target\release\RustPowerToys\RustPowerToys-setup.exe`

## Licencia

MIT
