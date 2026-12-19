// =============================================================================
// EH3D-SERVER - src/lib.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The EH3D server: the center of the EH3D programs. DRILLPRO, ROUTEPRO, the Android app, the Studio and the panel next to the machine
//! send it jobs; it plans them, runs them on the machine through its node and tells everybody how they go.
//!
//! The planning and the execution are the libraries of EH3D-DRILLPRO and EH3D-ROUTEPRO, so there is one implementation of them, not one per client.

pub mod api;
pub mod api_app;
pub mod api_artifacts;
pub mod api_auth;
pub mod api_catalogs;
pub mod api_compat;
pub mod api_pnp_nodes;
pub mod api_printers;
pub mod api_projects;
pub mod api_pstore;
pub mod api_push;
pub mod api_slice;
pub mod api_tasks;
pub mod api_work;
pub mod app_update;
pub mod apps;
pub mod artifacts;
pub mod audit;
pub mod auth;
pub mod bambu;
pub mod bambu_command;
pub mod bambu_mqtt;
pub mod bambu_net;
pub mod bambu_source;
pub mod bambu_state;
pub mod bgcode;
pub mod cam;
pub mod catalogs;
pub mod check;
pub mod cnc;
pub mod compat;
pub mod config;
pub mod design;
pub mod emergency;
pub mod errors;
pub mod feed;
pub mod gcode;
pub mod gcode_run;
pub mod gerber;
pub mod head;
pub mod heatshrink;
pub mod ids;
pub mod inflate;
pub mod inspect;
pub mod jobs;
pub mod laser;
pub mod laser_bridges;
pub mod laser_grbl;
pub mod machines;
pub mod marlin;
pub mod mdns;
pub mod multipart;
pub mod objects;
pub mod panic;
pub mod pcb;
pub mod phone_files;
pub mod plan;
pub mod plugin_bambu;
pub mod plugin_cad;
pub mod plugin_cam;
pub mod plugin_cnc;
pub mod plugin_gerber;
pub mod plugin_laser;
pub mod plugin_pcb;
pub mod plugin_pnp;
pub mod plugin_printer3d;
pub mod plugin_vision;
pub mod plugins;
pub mod pnp;
pub mod pnp_nodes;
pub mod policy;
pub mod printer3d;
pub mod printer_access;
pub mod printer_drivers;
pub mod printer_history;
pub mod printer_lan;
pub mod printer_readers;
pub mod printer_status;
pub mod printers;
pub mod projects;
pub mod pstore;
pub mod push;
pub mod secrets;
pub mod settings;
pub mod settings_write;
pub mod simclock;
pub mod simjobs;
pub mod slicer;
pub mod spindle;
pub mod state;
pub mod store;
pub mod sync;
pub mod tasks;
pub mod tickets;
pub mod tighten;
pub mod tls_pin;
pub mod updates;
pub mod work;
