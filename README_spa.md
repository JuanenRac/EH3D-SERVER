<!-- =============================================================================
EH3D-SERVER
Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/EH3D_BANNER.svg" alt="EH3D-SERVER banner" width="100%">
</p>

# <img src="images/brand/png/icon-64.png" alt="" width="40" height="40" align="absmiddle"> EH3D-SERVER

<p align="center"><a href="README.md">🇺🇸 English</a> | 🇪🇸 <b>Español</b> | <a href="README_fra.md">🇫🇷 Français</a> | <a href="README_ita.md">🇮🇹 Italiano</a> | <a href="README_deu.md">🇩🇪 Deutsch</a> | <a href="README_zho.md">🇨🇳 中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | <a href="README_por.md">🇵🇹 Português</a></p>

### El centro de los programas EH3D: recibe trabajos de DRILLPRO, ROUTEPRO y de los clientes futuros, los planifica, los ejecuta en la máquina a través de su nodo y cuenta a todos cómo van

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Stack-Rust-DEA587.svg" alt="Rust">
  <img src="https://img.shields.io/badge/Languages-8-00E5FF.svg" alt="Languages">
  <img src="https://img.shields.io/badge/Version-0.5.0-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-4CAF50.svg" alt="Maturity">
</p>

---

**Comprobación de honestidad - lo que se ejecuta hoy:** un servidor en Rust (axum) con interfaz REST y websocket que guarda usuarios, máquinas y trabajos, planifica un trabajo de taladrado o de fresado (agujeros y trayectorias, o un fichero Excellon o HP-GL con su tabla de herramientas) con las bibliotecas de EH3D-DRILLPRO y EH3D-ROUTEPRO, muestra una vista previa y lo ejecuta en una máquina a través de su EH3D-NODE-BUNGARD o en un simulador, con los diálogos del operador, una parada y cada cambio contado según ocurre. 1908 pruebas se ejecutan en un ordenador, los trabajos contra el simulador. **Todavía no se ha ejecutado nada en una máquina real a través de él**, no termina TLS y de los clientes además de los programas, EH3D-STUDIO existe (nunca probado con una máquina real) y la app de Android y el panel junto a la máquina todavía no existen. También es el servidor de toda aplicación de EH3D, con cuatro servicios comunes (un almacén de proyectos, catálogos compartidos, plugins de máquina con una cola de trabajos y un flujo de eventos, y un inicio de sesión único); solo se ejecutan en las pruebas y ninguna aplicación los usa todavía.

---

> **Estado de seguridad (safety) y de seguridad informática:** esto no es un sistema de seguridad (safety). Un trabajo nunca arranca solo: lo arranca una persona con el rol de operador, un trabajo cada vez en una máquina, y la planificación rechaza agujeros y trayectorias fuera de la mesa y herramientas que faltan o están fuera de rango. Cada petición necesita un token (un observador lee, un operador ejecuta trabajos, un administrador gestiona usuarios, tokens y máquinas); las contraseñas se guardan como hashes Argon2, los tokens de sesión y de programa solo como SHA-256, y la API nunca muestra el token de un nodo. El servidor es para la casa o una VPN hacia ella: pon HTTPS delante antes de que le llegue nada de fuera. La parada de la máquina no depende solo del servidor: el nodo se detiene solo cuando su enlace calla. El proyecto es independiente: no está hecho, avalado ni respaldado por Bungard Elektronik.

## 📋 De un vistazo

| | |
|---|---|
| Versión | `0.5.0` |
| Madurez | Funcional |
| Pruebas | 1908 |
| Pila tecnológica | Rust (axum, tokio) |
| En hardware real | No: probado contra el simulador; todavía no se ha ejecutado nada en una máquina real a través del servidor |

**Ir a:** [Resumen](#-resumen) · [Arquitectura](#-arquitectura) · [Inicio rápido](#-inicio-rápido) · [Pruebas](#-pruebas) · [Estructura](#-estructura-del-repositorio) · [Relacionados](#-proyectos-relacionados)

## 🚦 Estado del proyecto

Cada línea es una parte de este repositorio y la luz dice hasta dónde llega hoy. Se escribe con lo que el repositorio puede demostrar (pruebas, compilaciones, ejecuciones), no con lo previsto.

🟢 Hecho y verificado · 🟡 Funciona, con límites conocidos · 🟠 Hecho a medias o sin verificar · 🔴 Sin hacer o sin funcionar

| Área | Estado | Qué significa aquí |
|---|---|---|
| Software | 🟡 | Un servidor en Rust (axum) guarda usuarios, máquinas y trabajos, planifica trabajos de taladrado y fresado con las bibliotecas de EH3D-DRILLPRO y EH3D-ROUTEPRO, muestra una vista previa y ejecuta el trabajo con diálogos de operador y una parada. |
| Pruebas | 🟡 | Pasan 1908 pruebas (`cargo test`): 950 en los módulos y 958 de la interfaz de extremo a extremo, con trabajos en el simulador (55 en `tests/api.rs`, 7 con los programas reales en `tests/programs.rs`). |
| Interfaz para clientes (API) | 🟡 | Las peticiones REST y los eventos del websocket están escritos en `docs/API.md` (las rutas, además, en el contrato OpenAPI `docs/openapi.yaml`) y cubiertos por las pruebas; hasta ahora solo los usa la conexión al servidor de los propios programas. |
| Servicios comunes | 🟠 | El almacén de proyectos, los catálogos compartidos, los plugins de máquina con su cola y sus eventos, y el inicio de sesión único funcionan en las pruebas en un ordenador; ninguna aplicación los usa todavía, nada ha corrido en una máquina real a través de la cola y los catálogos no se han cargado con los datos reales de sus programas. |
| Clientes | 🔴 | EH3D-STUDIO y la app de Android lo usan (ninguno probado con una máquina real); la app de iOS y los paneles táctiles junto a las máquinas están en desarrollo y no han funcionado en hardware. |
| Seguridad | 🟡 | Cada petición necesita un token con uno de tres roles, las contraseñas son hashes Argon2 y las contraseñas erróneas se ralentizan; el servidor no termina TLS (pon HTTPS delante) y no ha tenido revisión independiente. |
| Hardware real | 🟠 | Los trabajos solo se han ejecutado contra el simulador: nada se ha ejecutado en una máquina real a través del servidor. |
| Despliegue | 🟠 | Una unidad de systemd y `docs/DEPLOY.md` describen el servicio en la CM5; este repositorio no registra ningún despliegue como hecho. |
| Integración | 🟠 | Planifica con las mismas bibliotecas que EH3D-DRILLPRO y EH3D-ROUTEPRO (sus carpetas deben estar junto a esta) y habla con el enlace de EH3D-NODE-BUNGARD, al que solo ha llegado a través del simulador. |
| Documentación | 🟡 | README en ocho idiomas, la referencia de la API y la guía para ejecutarlo como servicio. |

## 🎯 Resumen

* Los **trabajos**: un trabajo de taladrado (agujeros y herramientas, o un fichero `.NCD` con su tabla de herramientas) o de fresado (trayectorias y herramientas, o un fichero `.PLT` con su tabla de herramientas), planificado con las bibliotecas de los programas, de modo que el cliente dibuja y la máquina hace exactamente lo mismo; se rechaza con un código cuando un agujero queda fuera de la mesa o falta una herramienta.
* **Trabajos de G-code libre:** un trabajo `kind: gcode` lleva el texto de un programa; el servidor lo limpia (sin comentarios ni órdenes de ajustes del controlador), juzga su `S` y su `F` contra el husillo de la máquina y lo ejecuta línea a línea en el simulador o en un controlador GRBL de un puerto serie del servidor (`connection.kind = grbl`, una compilación con `--features serial`). El trabajo puede pausarse (`pause`), soltarse (`resume`) y detenerse (`cancel`). Una parada detiene el avance y solo reinicia el controlador cuando este dice que la máquina está quieta. Un trabajo detenido sigue desde la línea a la que llegó, tras la confirmación del operador: sube a una altura segura, arranca el husillo y espera su tiempo, va al punto, baja y continúa. Antes de volver a encender el husillo o el láser, el trabajo pregunta una segunda vez, con su propia pregunta, salvo que se haya dicho que la máquina lleva husillo (`tool_head`); un láser solo se enciende cuando el cabezal ya está sobre el punto. Antes de que la herramienta vuelva a bajar a la pieza, con el cabezal sobre el punto y el husillo que el programa tenía en marcha ya girando, toda máquina que no se haya dicho que lleva láser pregunta una vez más, con su propia pregunta (`pause.plunge`). Si el estado del controlador o la posición no son seguros, se rechaza con el motivo. Probado solo en el simulador, nunca en un controlador GRBL real. Un programa que el controlador leería de otra forma que el servidor (una palabra ilegible o repetida, una orden del controlador en medio de una línea, código tras `M2`/`M30`, una espera del operador con el husillo en marcha) se rechaza con la línea y el motivo.
* La **vista previa**: el trabajo en el orden en que lo hace la máquina, las herramientas con su número, la caja envolvente, una estimación del tiempo y el elemento en el que termina cada agujero: lo que una pantalla necesita para dibujar la placa y seguir el trabajo.
* La **ejecución**: un trabajo está listo hasta que una persona lo arranca; corre sobre la biblioteca de los programas (el saludo, el armado, la referencia, los agujeros, la parada), espera en los diálogos del operador (cambiar la herramienta, confirmar el husillo) hasta que alguien confirma, y se puede parar; la máquina se detiene con los drivers apagados.
* Las **máquinas**: de cada una, cómo llegar a ella (un EH3D-NODE-BUNGARD por la red, o el simulador), el texto de sus ficheros de configuración y los valores ajustados en ella, de modo que la calibración de una máquina vive en un solo sitio para todos los clientes.
* La **flota y las estaciones**: cada máquina pertenece a una estación (el banco, la sala, el taller) y `GET /api/v1/fleet` responde por todas a la vez, agrupadas por estación, con lo que hace cada una (libre, ocupada, esperando al operador), su trabajo con el progreso y el número de trabajos listos; las máquinas trabajan a la vez, un trabajo en cada una.
* Las **personas y los programas**: usuarios con tres roles, tokens para programas que se muestran una vez, una ralentización ante contraseñas erróneas y un código de puesta en marcha en la consola para el primer administrador.
* Los **eventos**: un websocket que envía cada cambio de un trabajo según ocurre.
* El **servicio**: un binario y un pequeño fichero de texto de ajustes, en el puerto 18200 por defecto (no el de ARMOR ni el de HYDRA-UMC), con una unidad de systemd para la CM5.
* **Previsto, aún sin construir**: HTTPS en el propio servidor y el uso de los LED del nodo y su búfer para terminar un trabajo retenido cuando el servidor desaparece.
* **Una simulación en seco del plan exacto y comprobaciones de cordura en la vista de cada trabajo:** los pasos de un trabajo de taladrado o fresado se siguen sobre el papel, como los lee la controladora, y la vista lleva `dry_run` (hasta dónde llega cada eje desde sus finales, dónde acaba el plan, los pasos y los segundos) y `warnings` (una unidad probablemente equivocada, un trabajo mayor que la mesa, una escala distinta de 1). Un plan que saca un eje del recorrido del archivo de la máquina se rechaza con `outside_course`, o solo se lista cuando el ajuste de la máquina dice `dry_run = warn`; `dry_run_margin_mm`, `sanity_tiny_mm` y `sanity_far_mm` son claves del mismo ajuste. La medida y el resumen vienen de `eh3d-summary` en EH3D-COMMON, de modo que todos los programas dicen lo mismo.
* **El radio de la fresa en los trabajos de fresado:** cuando el ajuste de una máquina da el diámetro de su fresa (`cutter_mm`, `cutter_mm_tN`), un fichero de trazado se corta con la compensación de EH3D-ROUTEPRO (contornos hacia fuera, huecos hacia dentro, trayectorias abiertas como se dibujaron, rechazado si la fresa no cabe) y la vista muestra el recorrido que de verdad se corta. Las trayectorias enviadas ya calculadas quedan como se envían salvo que la petición diga `compensate_paths`. Sin diámetro nada cambia. No probado en una máquina.
* **Algunos ajustes se pueden cambiar desde un cliente:** un administrador escribe con `PUT /api/v1/settings/values` los ajustes que no pueden relajar ninguna protección (historial conservado, sondeos, las tareas de cálculo) y, solo hacia un valor más estricto (más bajo), los límites (tamaños, cantidades y tiempos de lo que acepta el servidor: uno más alto se rechaza con `setting_not_stricter`); los comentarios de `server.cfg` se conservan, el cambio queda en la auditoría y hace falta reiniciar. `settings_write = false` lo desactiva; la unidad de systemd deja que el servidor escriba la carpeta de sus ajustes (`docs/DEPLOY.md`). Ningún cliente lo usa todavía.
* **Los cuatro servicios comunes, para toda aplicación de EH3D:** un **almacén de proyectos** (ficheros con todas las versiones conservadas y comprobadas, `If-Match` para que dos personas no se pisen, un bloqueo de edición, importación y exportación del contenedor `.eh3dproj`), **catálogos compartidos** (materiales, herramientas, perfiles de máquina, bibliotecas y la base de componentes, con búsqueda y `ETag`), **plugins de máquina** (cualquier tipo de máquina tras una sola interfaz, una cola de trabajos con historial, un flujo de eventos del servidor y notificaciones) y **un solo inicio de sesión** (la aplicación y el rol como datos de la sesión, sesiones que se pueden listar y cerrar, una política de contraseñas y de bloqueo). Véase [docs/SERVICES.md](docs/SERVICES.md).
* **Revisiones retiradas:** el propietario o un administrador puede retirar una revisión de un proyecto sin borrar su fichero, y restaurarla después. Queda registrado quién y cuándo, no se muestra salvo que se pida y no se puede crear ningún trabajo nuevo a partir de ella.

## 🧩 Papel en EH3D

EH3D-SERVER es el centro de la familia EH3D: los programas le envían sus trabajos, habla con las máquinas a través de sus nodos y los demás clientes ven y envían los mismos trabajos por la misma interfaz. Usa las bibliotecas de [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) y [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) y habla con [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD).

## 🏛️ Arquitectura

<p align="center">
  <img src="images/architecture.svg" alt="Arquitectura de EH3D-SERVER: quién lo usa, qué contiene y de qué depende" width="100%">
</p>

Cómo encajan las partes de este repositorio: quién lo usa, qué contiene y de qué depende. La imagen se dibuja desde `docs/architecture.json` y se comprueba contra el código.

## ✨ Funciones

* **Una vista previa que es el plan:** la vista previa y la ejecución real salen de la misma planificación, así que lo que dibuja el cliente es lo que hace la máquina.
* **Un trabajo nunca arranca solo:** se crea listo y solo lo arranca un operador; un trabajo cada vez en una máquina (`409 machine_busy`).
* **Diálogos del operador por la red:** el trabajo se detiene en el cambio de herramienta y en la confirmación del husillo hasta que un cliente confirma.
* **Un trabajo de taladrado o fresado se puede pausar (probado solo en el simulador, no en una máquina):** `pause` lo detiene al acabar el taladro o el tramo en curso, con el cabezal apartado de la pieza. Si la pausa paró el husillo (`pause_spindle = stop`), una respuesta que nombra su pregunta lo arranca y una segunda deja que el cabezal siga; nada las confirma por sí solo.
* **Salir de una pausa en láser se confirma aparte:** al reanudar, la controladora vuelve a encender el haz, así que en una máquina con `tool_head: "laser"` la primera reanudación solo pregunta y el trabajo sigue cuando una persona confirma esa pregunta nombrándola (`grbl_laser_pause_confirm`, activado por defecto). Probado solo en el simulador, no en una máquina.
* **Puentes, perforado y ajuste de un trabajo láser en marcha (apagado de serie, solo simulador, sin probar en máquina):** con `laser_vector_bridges` un corte de un trabajo vectorial puede dejar puentes o trazos sin cortar; con `laser_live_adjust` una persona puede cambiar la potencia y la velocidad de un trabajo en marcha (`POST /work/machines/{id}/laser/adjust`), nunca más allá de los límites del servidor (`laser_live_adjust_power_max_pct` y `laser_live_adjust_speed_min_pct`: de serie solo se baja la potencia y solo se sube la velocidad) ni de los de la máquina.
* **Ancho del haz, rayado y registros compartidos de PNP y LASER (solo en simulador, sin probar en máquina):** con `laser_vector_shape` (apagado de serie) un corte vectorial puede compensar el ancho del haz y un grabado puede rellenar sus formas cerradas, dentro de los mismos límites de potencia, avance y mesa; el servidor guarda además las fases de las placas de pick-and-place y los resultados de las pruebas de material de láser (solo registros: nada se mueve).
* **Eventos en vivo:** un websocket cuenta cada cambio de un trabajo según ocurre, con el resumen de los trabajos al conectar.
* **Calibración en un solo sitio:** los ficheros de configuración y los valores ajustados de cada máquina se guardan en el servidor, así que todos los clientes planifican con los mismos números.
* **Un trabajo que corría cuando el servidor se detuvo se marca como fallido:** nadie sabe dónde estaba la máquina, así que nada se reanuda solo.
* **Ficheros duraderos:** los usuarios, los tokens, las máquinas y los trabajos son ficheros JSON que se escriben mediante un fichero temporal que se vuelca al disco antes de sustituir al antiguo, y después se vuelca la carpeta; el fichero que se sustituye se conserva una vez como `<nombre>.bak`. Un fichero dañado sigue siendo un error, nunca un reinicio silencioso desde cero, pero si la copia está bien el error la nombra y dice cómo recuperar (copiarla encima del fichero); nunca se carga sola.
* **Actualizaciones desde GitHub:** con `updates_dir` el servidor ofrece a un administrador la comprobación de las últimas versiones de sí mismo y de EH3D-STUDIO y su actualización (`/api/v1/updates`); un pequeño ayudante lanzado por systemd (`deploy/eh3d-update.py`) descarga, comprueba el SHA-256 de cada fichero, rechaza un archivo con nombres fuera de su carpeta, sustituye la carpeta instalada (la anterior se conserva como `.previous`) y reinicia el servicio. Exige una firma: la máquina necesita el fichero `/etc/eh3d-update.signers` y la release debe publicar la firma OpenSSH (`.sig`) de cada fichero, que tiene que verificarse; sin el fichero, o sin una `.sig` válida, no se instala nada. Una release posterior a la última publicada sin ella necesita además su ficha, `eh3d-release.json` (repositorio, versión y nombre, arquitectura y SHA-256 de cada fichero), firmada del mismo modo: no se instala nada si falta, si la firma otra clave o si no coincide con lo descargado. La instalación comprobada solo por el hash hay que permitirla a propósito (el interruptor `update_allow_unsigned` de la página de seguridad de Studio, `require_signature` en los ajustes del ayudante o su opción `--allow-unsigned`), y aun así una firma publicada debe verificarse. Se reemplaza a sí mismo con la copia que viene en la release. Se ha probado con GitHub y systemd sustituidos por simulaciones, nunca en una instalación real. Un administrador también puede volver a la versión que dejó la última actualización y vaciar el historial de actualizaciones.
* **Operación:** SIGTERM (`systemctl stop`) detiene las máquinas que están en marcha y luego el servidor, en orden; la unidad de systemd está endurecida (`UMask=0077`, grupo `dialout`, sin carpetas personales, sin nuevos privilegios); `GET /api/v1/health` da la versión, la revisión de la interfaz y `ok` o `degraded` (un disco lleno o de solo lectura, o un pánico que envenenó un cerrojo, que ahora el servidor supera), y más a quien ha iniciado sesión; un temporizador nocturno copia la carpeta de datos (`deploy/eh3d-backup.py`); `deploy/Caddyfile.example` y `docs/DEPLOY.md` dan HTTPS con Caddy. Estos ficheros se prueban como ficheros, nunca en la CM5.
* **Salud, soporte y copia de seguridad:** un administrador ve procesador, memoria, disco y temperatura del equipo, descarga un paquete de soporte sin nombres, direcciones ni secretos y, con `backup_enabled`, hace una copia cifrada de la carpeta de datos y la restaura en el siguiente arranque (`/api/v1/system`). Probado solo en las pruebas.
* **Quién tiene que demostrar más:** un acceso desde un puesto registrado pide el código de la verificación en dos pasos salvo que ese puesto tenga permiso para no pedirlo (apagado de serie); la copia de seguridad vuelve a pedir la contraseña y el código; un fichero `.eh3d` con código fuente solo lo descarga un administrador; las contraseñas de un paquete de fábrica solo viajan por HTTPS o desde el equipo del servidor. Crear un usuario, poner una contraseña, subir un rol, crear o renovar un token y quitar los dos pasos a otra persona también piden la contraseña de la cuenta (y el código, con la verificación en dos pasos activada; no se obliga a activarla); un token de programa no hace nada de esto salvo que `tokens_manage_accounts` esté activado (apagado de serie). Studio y las apps móviles tienen que seguir estas reglas ([docs/CLIENT_SYNC.md](docs/CLIENT_SYNC.md)). Probado solo en las pruebas.
* **El nodo del cabezal de taladro a través del servidor:** cuando la configuración de una máquina nombra el nodo (`head_address`, `head_token`), el servidor transmite su estado (`GET /api/v1/machines/:id/head/status`), su cámara como MJPEG (`.../head/stream`, con el token en la dirección para un navegador) y una medida de la mesa (`POST .../head/measure`, operador), así un programa de otra red llega a él con el mismo acceso. Probado con un nodo simulado, nunca con uno real.
* **Las versiones de los nodos, solo lectura:** con `node_versions_enabled`, `GET /api/v1/nodes/versions` pone junto a cada nodo de alimentadores, de cabezal y del cabezal de taladrado la versión que dice y la que espera `server.cfg`, y marca los antiguos y los que no dicen ninguna. Esta ruta solo lee. Apagado de serie; probado solo con nodos en memoria.
* **Actualizar los nodos de taladrado, apagado de serie:** con `node_update_enabled` un administrador envía desde el servidor a un nodo de taladrado una imagen de firmware firmada, confirmando cada vez con la contraseña de la sesión (y el código del segundo paso) y con la máquina parada; cada nodo tiene su propia clave, que genera el servidor y muestra una sola vez, y se le habla por HTTP o por HTTPS fiándose solo del certificado cuya huella ha confirmado una persona (`docs/NODE_UPDATE.md`). Probado solo con un nodo en memoria, nunca en un nodo real.
* **La verificación de calidad con la cámara del cabezal:** el servidor enciende el aro de LEDs, toma una foto del nodo, la juzga con el analizador del taller (el perfil de cada máquina lo guarda el servidor), hace que el aro diga cómo fue (verde, o rojo parpadeando) y guarda la última verificación para que la pantalla junto a la máquina y los móviles la muestren: `GET/POST .../head/light`, `GET .../head/snapshot`, `POST/GET .../head/inspect`, `GET/PUT .../head/inspect/profile` y `POST .../head/inspect/calibrate`.
* **El husillo de la máquina:** `GET` y `PUT /api/v1/machines/:id/spindle` dicen qué husillo lleva la máquina (`original` o `vfd`) y sus límites (revoluciones, avance de corte, avance de penetración, broca más gruesa); un trabajo que pide más se rechaza con `spindle_limit` (el interruptor de seguridad `guard` es `reject` por defecto; con `warn` el trabajo pasa con las revoluciones recortadas al máximo del husillo y cada exceso listado en `spindle_warnings`).
* **Fabricación (apagada de serie):** las ramas de fabricación de un fichero `.eh3d` del almacén (code, firmware, assembly, test, production, product), un paquete para la fábrica firmado en el equipo de su dueño, de modo que el servidor nunca tiene la clave, y la importación de los lotes que vuelven; un lote de otro proyecto se rechaza siempre, y los resultados sin una firma que verifique se rechazan salvo que un administrador pida aceptarlos. Probado solo en las pruebas. Ver [docs/FABRICATION.md](docs/FABRICATION.md).
* **Un almacén de proyectos con versiones:** un fichero nunca se sobrescribe, cada escritura es una versión nueva con su SHA-256, una escritura sobre un fichero existente debe decir de qué versión parte (`If-Match`), los bytes se comprueban contra su hash en cada lectura y se rechazan los nombres que podrían salir de la carpeta o que son de Windows.
* **Máquinas tras plugins:** las máquinas Bungard son el plugin `bungard` (mismas máquinas, mismos trabajos, mismas rutas antiguas) y un plugin `demo` sin hardware sirve a las pruebas, y los simuladores `laser` (límites de potencia y de avance, una parada de emergencia que bloquea), `pnp` (alimentadores y trabajos de colocación) y `pcb` (comprobaciones e informes) sirven a los programas de láser, de pick-and-place y de placas; `cnc` (un programa limitado al recorrido, un jog con límites, una parada de emergencia que bloquea hasta que un administrador la libera), `gerber` y `cam` (comprobaciones de Gerber, G-code para taladrar, contornos y aislamiento) e `printer3d` (límites de temperatura por modelo, calentadores vigilados, controladores para Moonraker y OctoPrint) hacen lo mismo para los programas de CNC, de herramientas de placas y de impresión 3D; una cola genérica guarda el historial de cada trabajo y un flujo de eventos (`GET /api/v1/events/stream`) deja a un cliente reconectar con `Last-Event-ID` sin perder nada. Todos estos plugins son **solo simulador**: sus capacidades dicen `evidence: simulator` y el detalle de cada una de sus máquinas dice `simulator_only`, y nada se ha ejecutado en un láser, una fresadora, una pick-and-place, una estación de placas o una impresora reales a través del servidor. El servidor puede anunciarse en la red local (`_eh3d._tcp`, apagado por defecto), sirve su propio contrato en `GET /api/v1/openapi.json` y, tras un interruptor apagado por defecto y una clave por máquina, responde rutas de solo lectura para clientes de Moonraker y OctoPrint. También simulados: `vision` (los resultados de los programas de cámara como artefactos `vision-<kind>.json`) y `cad` (comprobaciones e informes del fichero de proyecto de PHOENIX-CAD), una impresora Marlin en una línea serie simulada y, como experimento, una impresora Bambu Lab en modo LAN que nunca acepta un certificado que no sea el fijado; una ruta de granja reparte una impresión entre las impresoras libres y deja cada copia esperando a una persona; tras otros dos interruptores, apagados por defecto, las rutas de compatibilidad también pueden escribir (subir a la cola, pausar, cancelar) y el servidor puede laminar una malla a G-code dentro de los límites de un perfil de impresora. La ruta de laminado también puede dar el programa como archivo G-code binario (`.bgcode`) y leer uno, y lee archivos 3MF cuyo modelo está comprimido con deflate; tras el interruptor `bambu_lan_enabled`, apagado por defecto, el servidor puede llegar a una impresora Bambu Lab real por TLS con su certificado fijado por huella, un experimento que solo se ha probado con una impresora en memoria. Para la lectura de una impresora sin huella fijada, el interruptor `bambu_remember_certificate` (apagado por defecto) guarda el certificado que muestra la primera vez y después solo admite ese, hasta que un administrador haga olvidarlo. Con el interruptor `bambu_allow_files_read` (apagado por defecto), un operador puede además listar los ficheros `.3mf` del almacenamiento de una de esas impresoras y descargarlos, solo lectura: el servidor no puede subir, borrar, renombrar ni imprimir, y solo se ha probado contra una impresora hecha por las pruebas. Los nodos de alimentadores y de cabezal de una máquina pick and place (EH3D-NODE-PNP-FEEDER y EH3D-NODE-PNP-HEAD) se pueden registrar (`/api/v1/pnp/nodes`, apagado por defecto con `pnp_nodes_enabled`): el servidor les pregunta con su token, muestra su estado en la API y en la flota, y trata el silencio, un token rechazado o un nodo que dice estar a salvo como no listo, de modo que no arranca ningún trabajo de esa máquina mientras tanto (solo simulador: las pruebas preguntan a nodos en memoria). Con `pnp_head_outputs_enabled`, apagado de fábrica, una persona puede además usar el dosificador de pasta y los actuadores genéricos de un nodo de cabezal y ordenar su autocomprobación: encender algo exige el rol de operador, nunca el token de un programa ni un teléfono, la contraseña escrita de nuevo desde Studio, un nodo listo y ningún trabajo en marcha en su máquina; apagar y parar siguen abiertos, y la parada de todas las máquinas apaga esas salidas (probado solo contra un cabezal en memoria, nunca uno real). Un trabajo de láser, de pick and place o de CNC tiene un hash que una persona puede autorizar (`/api/v1/work/jobs/{id}/authorize`), y con `work_require_authorization` activado solo arranca con esa autorización. Las órdenes a una impresora con Klipper u OctoPrint se pueden apagar (`printer3d_lan_enabled`, encendido de serie): entonces se lee, y solo salen pausar, cancelar, apagar calentadores y la parada de emergencia.
* **Impresoras vigiladas, solo lectura:** una lista de impresoras 3D (Bambu Lab en modo LAN por TLS con certificado fijado, Klipper mediante Moonraker, o simuladas) cuyo estado lee el servidor y muestra en `/api/v1/printers`: temperaturas, progreso, tiempo restante, capas, alertas y si hay cámara. Nunca envía a una impresora una orden, G-code ni un fichero, y ninguna ruta podría hacerlo. Apagado hasta `printers_enabled`; el código de acceso o la clave de una impresora se guarda aparte y se muestra como `***`. Probado solo con impresoras en memoria: nada se ha ejecutado contra una impresora real. Cada impresora tiene además su estado y sus avisos en palabras claras en los ocho idiomas (`GET /api/v1/printers/{id}/access`, con un sonido, un texto para voz y una indicación de texto grande para que los usen los clientes) y un historial de cómo empezaron y acabaron sus impresiones (`GET /api/v1/printers/{id}/history`); las traducciones no las ha revisado un hablante nativo.
* **Un inicio de sesión para toda aplicación:** la sesión dice para qué aplicación es, cada persona ve y cierra sus sesiones abiertas y un administrador las de cualquiera, las contraseñas y el bloqueo siguen los ajustes, y la auditoría guarda los inicios de sesión, los rechazos y los cierres, nunca un secreto; `GET /api/v1/auth/policy` enseña al Studio los interruptores de seguridad.
* **Mover a mano desde Studio:** un movimiento a mano o un disparo de prueba desde Studio exigen volver a escribir la contraseña (la comprueba el servidor y caduca tras `motion_unlock_s` sin uso, 5 minutos por defecto) y un botón mantenido, como desde un móvil; al soltarlo, o al perder la página o la red, la máquina se detiene. Probado solo en los simuladores. Ambos están **apagados de serie**: antes un administrador activa `hand_motion_enabled`.
* **Estado por MQTT, apagado de serie:** con `mqtt_publish_enabled` el servidor publica su estado, el recuento de trabajos y el estado y avance de cada máquina en tu broker MQTT. Solo publica: no acepta órdenes ni envía nombres o secretos. Probado solo contra un broker en memoria ([docs/MQTT.md](docs/MQTT.md)).
* **Programas enviados desde el móvil a CNC y láser, apagado de fábrica:** una lista corta de lo que puede llevar el archivo y después los límites de la máquina; el trabajo queda siempre retenido y solo se arranca desde Studio o un panel, nunca desde el móvil. Solo simulador.

## 🔒 Seguridad y protección

| Amenaza | Defensa |
|---|---|
| Cualquiera en la red enviando peticiones | cada petición salvo la comprobación de salud, la primera puesta en marcha y el inicio de sesión necesita un token (`Authorization: Bearer`, o `?ticket=` para el websocket); tres roles: el observador lee, el operador ejecuta trabajos, el administrador gestiona usuarios, tokens y máquinas |
| Adivinar una contraseña | cinco contraseñas erróneas bloquean el nombre, 30 s y luego 60 s, 120 s y así mientras sigan (`429 throttled`); la respuesta no dice qué parte falló, y un nombre desconocido cuesta lo mismo que uno conocido |
| Una copia de la carpeta de datos | las contraseñas son hashes Argon2id; los tokens de sesión y de programa son aleatorios y solo se guarda su SHA-256, así que una copia de la carpeta no inicia sesión a nadie; la API nunca muestra el token de un nodo |
| Apoderarse de un servidor recién instalado | el primer administrador se crea con un código de puesta en marcha que solo imprime la consola |
| Dejar fuera a todos | el último administrador no se puede borrar, desactivar ni degradar (`409 last_admin`) |
| Un trabajo que arranca solo o un segundo trabajo en una máquina | un trabajo se crea listo; solo un operador lo arranca, y una máquina ejecuta un trabajo cada vez |
| Un plan que chocaría con la mesa o usaría una herramienta que falta | la planificación rechaza con un código agujeros y trayectorias fuera de la mesa y herramientas que faltan o están fuera de rango |
| El servidor muere mientras la máquina se mueve | el nodo se detiene solo cuando su enlace calla; el trabajo se marca como fallido y no se reanuda solo; el servicio detiene sus trabajos con SIGINT |
| Una petición enorme | el cuerpo está limitado (`max_body_mb`, 8 MB por defecto) |
| No saber quién hizo algo | una línea de auditoría por cada inicio de sesión (también los fallidos), trabajo, parada y cambio, en la consola y en `audit.jsonl`; un trabajo dice quién lo inició y quién lo detuvo; no se escribe ningún secreto |
| Un cliente que escribe su propia dirección en la cabecera del proxy | `X-Forwarded-For` solo se cree con `trust_forwarded_for` activado y solo en una conexión desde 127.0.0.1; desactivado por defecto |
| Un token de programa olvidado en un portátil prestado | los tokens pueden caducar (`days`, `token_default_days`) y la lista muestra cuándo se usó cada uno por última vez |
| Un hilo del servidor entra en pánico | con `exit_on_panic` (activado) se detienen los trabajos en marcha y el servidor sale para que systemd lo arranque de nuevo |
| Un fichero de datos dañado | un error, nunca un arranque silencioso desde cero |
| Un servicio con demasiados derechos | la unidad de systemd corre con su propio usuario, con `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` y solo tres carpetas escribibles (datos, actualizaciones y ajustes) |
| Un trabajo que pide al husillo más de lo que da | con un husillo elegido para la máquina, la planificación rechaza (`422 spindle_limit`) revoluciones o avances por encima de sus límites, tanto al crear el trabajo como al iniciarlo; el interruptor es `reject` salvo que un administrador ponga `warn` |

**Lo que no se defiende:** el servidor no termina TLS, así que los tokens y las contraseñas cruzan la red en claro salvo que se ponga HTTPS delante; el token del websocket va en la dirección; no ha tenido revisión independiente. Informa de una vulnerabilidad en privado (véase [SECURITY.md](SECURITY.md)).

## 🔌 Interfaces

| Interfaz | Qué es | Dónde |
|---|---|---|
| REST | `/api/v1/`: `health`, `setup`, `login`, `logout`, `session`, `account`, `users`, `tokens`, `updates`, `machines` (con `preview` y `jobs`), `jobs` (con `start`, `confirm`, `cancel`); JSON de entrada y de salida, errores como `{"error","detail"}` | [docs/API.md](docs/API.md), `src/api.rs` |
| Websocket | `GET /api/v1/events?ticket=...`: un `hello` con el resumen de los trabajos y luego `job` y `job_removed` en cada cambio | [docs/API.md](docs/API.md) |
| Hacia la máquina | la `connection` de una máquina es `node` (un EH3D-NODE-BUNGARD en una dirección con su token) o `demo` (el simulador) | [docs/API.md](docs/API.md), `src/machines.rs` |
| Línea de comandos | `eh3d-server [--config FICHERO] [--check]`; `--help` lo lista; `--check` verifica los ajustes y la carpeta de datos sin arrancar (código de salida 1 si una comprobación falla, 2 para una línea de órdenes incorrecta) | `src/main.rs` |
| Servicio | un binario, puerto 18200 por defecto, una unidad de systemd | [docs/DEPLOY.md](docs/DEPLOY.md), `deploy/eh3d-server.service` |
| Servicios comunes | `/api/v1/apps/{app}/projects`, `catalogs`, `plugins`, `work`, `notifications`, `auth`; `GET /api/v1/events/stream` envía eventos del servidor | [docs/SERVICES.md](docs/SERVICES.md), [docs/openapi.yaml](docs/openapi.yaml) |

## ⚙️ Configuración

`server.cfg` (o el fichero dado con `--config`) tiene 154 claves opcionales; una clave desconocida o un valor fuera de rango es un error al arrancar. `server.cfg.example` las explica.

| Clave | Por defecto | Rango | Qué hace |
|---|---|---|---|
| `listen` | `127.0.0.1:18200` | una dirección y un puerto | dónde escucha el servidor; solo este ordenador por defecto (18200 es su propio puerto) |
| `network_open` | `false` | true o false | escuchar en todas las direcciones del ordenador cuando `listen` es solo este ordenador; un interruptor de la página de seguridad, se lee al arrancar el servidor |
| `update_allow_unsigned` | `false` | true o false | dejar que el ayudante de actualizaciones instale una release sin firma cuando su hash es correcto; un interruptor de la página de seguridad (apagado: se exige firma) |
| `data_dir` | `data` | una carpeta | dónde se guardan usuarios, tokens, máquinas y trabajos; haz copia de seguridad |
| `session_hours` | 12 | de 1 a 720 | cuánto dura un inicio de sesión |
| `max_body_mb` | 8 | de 1 a 256 | la petición más grande, en megabytes |
| `keep_jobs` | 200 | de 10 a 100 000 | cuántos trabajos terminados conserva la lista |
| `exit_on_panic` | `true` | true o false | cuando un hilo entra en pánico: detiene las máquinas y sale para que el servicio lo reinicie (false: solo escribe el pánico) |
| `backup_enabled` | `false` | true o false | si un administrador puede hacer y restaurar copias cifradas de la carpeta de datos |
| `tokens_manage_accounts` | `false` | true o false | si un token de programa con permisos de administrador puede crear usuarios y tokens, poner contraseñas y subir roles |
| `trust_forwarded_for` | `false` | true o false | toma la dirección del cliente de `X-Forwarded-For`, solo en una conexión desde 127.0.0.1 (el proxy local) |
| `persist_sessions` | `false` | true o false | guarda los inicios de sesión en el disco (solo el hash de cada token) para que un reinicio no cierre la sesión a nadie |
| `token_default_days` | 0 | de 0 a 3650 | días que dura un token de programa cuando no se indica ninguno (0: no caduca) |
| `events_ping_s` | 30 | de 1 a 3600 | segundos entre los pings del websocket de eventos |
| `events_idle_s` | 90 | de 2 a 86400 | segundos sin ninguna señal (un pong cuenta) antes de cerrar ese websocket |
| `audit_file` | `true` | true o false | escribe la auditoría (quién hizo qué) en `audit.jsonl` además de la consola |
| `job_log` | `true` | true o false | escribe una línea al empezar y otra al terminar cada trabajo en `eh3d-jobs.log` |
| `log_max_kb` | 1024 | de 16 a 1048576 | kilobytes a los que se aparta la auditoría y el registro de trabajos (se conserva una copia anterior) |

Los límites y los interruptores de los servicios comunes (el almacén, los catálogos, la cola, el flujo de eventos, los inicios de sesión, las contraseñas) son claves del mismo fichero, cada una explicada en `server.cfg.example`; `GET /api/v1/auth/policy` enseña a un administrador los interruptores de seguridad.

Nombres de usuarios y tokens: letras, dígitos, `.`, `_` y `-`, hasta 32 caracteres; contraseñas: de 8 a 128 caracteres. Los valores ajustados en cada máquina no están aquí: viven en el registro de la máquina, en el formato del fichero de máquina de los programas.

## 🚀 Inicio rápido

Necesitas una cadena de herramientas estable de Rust, y EH3D-DRILLPRO y EH3D-ROUTEPRO junto a esta carpeta (el servidor usa sus bibliotecas).

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
python -I tools/ci_validate.py
```

Ejecútalo con `run.bat` (Windows) o `./run.sh` (Linux); compila primero si hace falta. Mientras no tiene usuarios, la consola muestra un código de puesta en marcha: crea el administrador con `POST /api/v1/setup`, inicia sesión, añade la máquina con la dirección y el token de su nodo y crea un token para cada programa. `server.cfg.example` lista los ajustes; `docs/DEPLOY.md` lo instala como servicio en la CM5.

## 🧪 Pruebas

La suite tiene 1908 pruebas (`cargo test`, ejecutadas en Windows y Linux en el CI con COMMON, DRILLPRO y ROUTEPRO descargados junto al servidor): 950 en los módulos (ajustes y sus rangos, usuarios, roles, tokens, la ralentización ante contraseñas erróneas, los ficheros y el libro de trabajos, la planificación), 55 de la interfaz de extremo a extremo a través del router real (`tests/api.rs`), 2 que mantienen los ejemplos de respuestas que leen los clientes (`tests/examples.rs`) y 7 con los programas reales enviando sus trabajos a un servidor real en un puerto real, con la máquina en el simulador (`tests/programs.rs`). Los demás ficheros de `tests/` suman 892 más (los cuatro servicios comunes con sus documentos, artefactos, tareas de cálculo, uso compartido, eventos, el catálogo de errores, las rutas del documento de la API, una parada por señal y un pánico). El CI también ejecuta `cargo fmt --all --check`, `cargo clippy` con advertencias como errores y `python -I tools/ci_validate.py`. Nada de esto se ha probado contra un nodo o una máquina reales. El ayudante que hace las actualizaciones tiene 74 pruebas más propias (`python -I tests/test_update_helper.py`, con GitHub y systemd sustituidos por simulaciones). Dos ficheros de pruebas más comprueban que un pánico que envenena un cerrojo no detiene el servidor (`tests/poison.rs`) y que el binario real se detiene con SIGTERM (`tests/sigterm.rs`, en Linux); la copia de seguridad y los ficheros del despliegue tienen 14 y 24 pruebas propias (`tests/test_backup.py`, `tests/test_deploy_files.py`). Otros dos ficheros de pruebas comprueban el websocket de eventos sobre un socket real (`tests/events.rs`, 3 pruebas) y el catálogo de códigos de error contra el código del servidor (`tests/errors.rs`, 3 pruebas). El contrato de las rutas se comprueba contra el router con `tests/openapi.rs` (6 pruebas) y con `python -I tools/check_openapi.py`, que el CI también ejecuta.

## 🏗️ Compilación y publicación

La versión vive en `Cargo.toml` y en `eh3d.project.json`, y cada versión tiene su entrada en [CHANGELOG.md](CHANGELOG.md). `build.sh` / `build.bat` compilan el binario de release (`target/release/eh3d-server`) con un panel en vivo, y `test.sh` / `test.bat` ejecutan solo las pruebas; ninguno cambia la versión. Todavía no se ha publicado ninguna versión. En una CM5 (Linux aarch64) se compila en la propia máquina; `docs/DEPLOY.md` lo instala como servicio.

## 📂 Estructura del repositorio

<p align="center">
  <img src="images/repository-structure.svg" alt="Estructura del repositorio EH3D-SERVER" width="100%">
</p>

<details>
<summary>Versión en texto del árbol</summary>

```text
EH3D-SERVER/
├── src/
│   ├── api.rs                                                                                           las rutas REST y el websocket
│   ├── auth.rs                                                                                          usuarios, roles, tokens y la ralentización ante contraseñas erróneas
│   ├── plan.rs                                                                                          de la petición a los elementos que ejecuta la máquina
│   ├── jobs.rs state.rs                                                                                 los trabajos y de qué se compone el servidor mientras corre
│   ├── audit.rs errors.rs panic.rs                                                                      auditoría, registro, códigos de error, salida por pánico
│   ├── machines.rs store.rs                                                                             las máquinas y los ficheros escritos a través de uno temporal
│   ├── config.rs lib.rs main.rs                                                                         el fichero de ajustes, la raíz de la biblioteca y el programa
│   ├── settings.rs                                                                                      el contrato de las claves de ajustes
│   ├── updates.rs  head.rs                                                                              las actualizaciones de los servicios
│   ├── inspect.rs                                                                                       la verificación de calidad con la cámara del cabezal
│   ├── gcode.rs gcode_run.rs                                                                            G-code libre: limpieza, lectura y ejecución en el simulador o en GRBL
│   ├── spindle.rs                                                                                       el husillo de una máquina, sus límites y el interruptor de seguridad
│   ├── pstore.rs api_pstore.rs                                                                          el almacén de proyectos: versiones, bloqueos, contenedor
│   ├── api_fabrication.rs                                                                               fabricación: ramas, paquete de fábrica, lotes
│   ├── catalogs.rs api_catalogs.rs                                                                      los catálogos compartidos: materiales, herramientas, bibliotecas
│   ├── plugins.rs work.rs feed.rs api_work.rs                                                           plugins de máquina, cola de trabajos, eventos, avisos
│   ├── laser.rs pnp.rs pcb.rs plugin_*.rs                                                               las máquinas simuladas de láser, pick-and-place y placa
│   ├── printers.rs api_printers.rs printer_readers.rs printer_status.rs                                 las impresoras 3D vigiladas, solo lectura
│   ├── printer_access.rs printer_history.rs                                                             las impresoras en palabras claras y el historial de sus impresiones
│   ├── bambu_state.rs bambu_source.rs bambu_net.rs bambu_command.rs bambu_files.rs                      el estado de una Bambu, solo lectura
│   ├── pnp_nodes.rs api_pnp_nodes.rs                                                                    los nodos de las máquinas pick and place
│   ├── pnp_head.rs api_pnp_head.rs                                                                      el dosificador, los actuadores y la comprobación de un cabezal, apagado de fábrica
│   ├── node_versions.rs                                                                                 las versiones de firmware de los nodos, solo lectura
│   ├── node_update.rs api_node_update.rs                                                                la actualización del firmware de los nodos de taladrado
│   ├── cnc.rs gerber.rs cam.rs                                                                          la máquina CNC simulada y los trabajadores Gerber y CAM
│   ├── mdns.rs compat.rs                                                                                anuncio mDNS y claves de compatibilidad
│   ├── printer3d.rs printer_drivers.rs simjobs.rs simclock.rs secrets.rs                                las impresoras 3D, sus controladores y lo que comparten las simulaciones
│   ├── marlin.rs bambu.rs bambu_mqtt.rs tls_pin.rs printer_lan.rs slicer.rs api_slice.rs multipart.rs   las impresoras Marlin y Bambu Lab (simuladas) y el laminador pequeño
│   ├── bgcode.rs inflate.rs heatshrink.rs                                                               archivos G-code binarios (.bgcode) y la compresión que usan
│   ├── apps.rs api_auth.rs                                                                              las aplicaciones y el login único para todas
│   └── backup.rs health.rs api_system.rs                                                                la salud del sistema, el paquete de soporte y la copia cifrada
├── tests/                                                                                               la interfaz de extremo a extremo en el simulador y los programas reales contra un servidor real
├── docs/                                                                                                la API, su contrato OpenAPI, la guía para ejecutar el servidor y los datos de las dos imágenes
├── deploy/                                                                                              las unidades de systemd y los ayudantes del servicio
├── server.cfg.example                                                                                   el fichero de ajustes con cada clave explicada
├── tools/                                                                                               comprobaciones de CI y README, OpenAPI, el panel de scripts y herramientas de imágenes
├── images/                                                                                              banner y las imágenes de Arquitectura y Estructura del repositorio
├── .github/                                                                                             flujos de CI y de publicación, plantillas de issues y pull requests
├── build.sh build.bat                                                                                   compila el binario de release con un panel en vivo
├── run.sh run.bat                                                                                       arranca el servidor (compila antes si hace falta)
├── eh3d.project.json                                                                                    manifiesto: versión, rol, madurez y comando de compilación
├── Cargo.toml Cargo.lock                                                                                el paquete de Rust, sus dependencias y las bibliotecas de los dos programas
├── rust-toolchain.toml                                                                                  la toolchain de Rust fijada
├── CHANGELOG.md                                                                                         qué cambió en cada versión
├── SECURITY.md SUPPORT.md                                                                               cómo informar de una vulnerabilidad y dónde preguntar
└── CONTRIBUTING.md CODE_OF_CONDUCT.md LICENSE                                                           cómo contribuir, el código de conducta y la licencia
```

</details>

## 🗺️ Hoja de ruta y límites conocidos

**Límites conocidos hoy**

* Nada se ha ejecutado en una máquina real a través del servidor: los trabajos solo han corrido contra el simulador y el enlace con EH3D-NODE-BUNGARD no se ha alcanzado de verdad.
* El servidor no termina TLS; pon HTTPS delante antes de que le llegue nada de fuera. No ha tenido revisión independiente.
* De los clientes además de los programas, existen EH3D-STUDIO y la app de Android; la app de iOS y los paneles táctiles están en desarrollo. Ninguno se ha probado con una máquina real.
* Necesita las carpetas de EH3D-DRILLPRO y EH3D-ROUTEPRO a su lado, porque usa sus bibliotecas.
* Un trabajo que corría cuando el servidor se detuvo se marca como fallido y no se reanuda.
* Ninguna aplicación usa todavía los servicios comunes (almacén de proyectos, catálogos, cola genérica, inicio de sesión único): están descritos y probados en un ordenador, no con un cliente real ni con una máquina real.

**Siguiente**

* Ejecutar un trabajo completo en una máquina real a través del servidor y del nodo.
* HTTPS en el propio servidor.
* Usar los LED del nodo y su búfer para terminar un trabajo retenido cuando el servidor desaparece.
* Construir el primer cliente además de los programas.

## 🌍 Idiomas

El README y los textos existen en inglés, español, francés, italiano, alemán, chino, japonés y portugués de Portugal.

## 🔗 Proyectos relacionados

* [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO): el programa de taladrado; su biblioteca planifica y ejecuta los trabajos de taladrado
* [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO): el programa de fresado; su biblioteca planifica los trabajos de fresado
* [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD): el nodo de la caja de la máquina con el que habla el servidor
* [EH3D-COMMON](https://github.com/JuanenRac/EH3D-COMMON): las partes comunes de la familia

## 📚 Documentación

* [La API](docs/API.md): cada petición, el trabajo y la vista que dibuja un cliente, los estados y el websocket.
* [Las rutas](docs/openapi.yaml): el contrato OpenAPI de cada ruta (rol, ámbito, esquemas, ejemplos y códigos de error), con su tabla en [docs/ROUTES.md](docs/ROUTES.md).
* [El contrato de ajustes](docs/CLIENT_SYNC.md): cada clave de `server.cfg` con su rango, valor por defecto, cómo se cambia y sus textos en ocho idiomas (`docs/settings-contract.json`, que sirve `GET /api/v1/settings/contract`), y cómo Studio y las apps se mantienen al día con él. `GET /api/v1/settings/values` es su vista ligera de solo lectura para cualquier sesión (unos KB, con `ETag`, sin secretos, textos ni rutas), para las pantallas de las máquinas.
* [Los servicios comunes](docs/SERVICES.md): el almacén de proyectos, los catálogos compartidos, los plugins de máquina con la cola y los eventos, y el inicio de sesión único, cada uno con su página ([PROJECT_STORE.md](docs/PROJECT_STORE.md), [CATALOGS.md](docs/CATALOGS.md), [MACHINE_PLUGINS.md](docs/MACHINE_PLUGINS.md), [AUTH.md](docs/AUTH.md)).
* [La ejecución del diseño, la auditoría y los interruptores de seguridad](docs/DESIGN_RUN.md): ejecutar el programa de diseño instalado sobre una placa de un proyecto, con el informe guardado como archivo del proyecto, y lo que el administrador lee y cambia con el servidor en marcha ([AUTH.md](docs/AUTH.md)).
* [Ejecutar el servidor](docs/DEPLOY.md): la compilación, el primer arranque, el servicio en la CM5 y la seguridad del despliegue.
* [Registro de cambios](CHANGELOG.md)

## 🤝 Contribuir y comunidad

* Antes de una pull request ejecuta `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` y `python -I tools/ci_validate.py`: todo debe pasar. Consulta [CONTRIBUTING.md](CONTRIBUTING.md) y el [código de conducta](CODE_OF_CONDUCT.md).
* El README existe en ocho idiomas: un cambio en el texto se hace en los ocho archivos, y las dos imágenes se dibujan a partir de `docs/architecture.json` y `docs/structure.json` con `tools/make_architecture.py` y `tools/make_structure.py`.
* Un cambio en una ruta de la API necesita su entrada en `docs/API.md`, una prueba a través del router real y, para una petición que cambia algo, el rol que puede hacerlo. También necesita su operación en el documento OpenAPI: ejecuta `python tools/make_openapi.py`, que escribe `docs/openapi.yaml`, `docs/openapi.json` y `docs/ROUTES.md`.
* Informa de una vulnerabilidad en privado: [SECURITY.md](SECURITY.md). Preguntas, ideas e informes: electrohobby3d@gmail.com ([SUPPORT.md](SUPPORT.md)).

## 👤 AUTOR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LICENCIA

Software: GPL-3.0-or-later. Véase [LICENSE](LICENSE). Los diseños de hardware de la suite usan CERN OHL-S.
