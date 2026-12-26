//! Link only native code for the current target.
fn main() {
    println!("cargo:rerun-if-changed=../../platform/Battery.h");
    println!("cargo:rerun-if-changed=../../platform/SoundCheck.h");
    println!("cargo:rerun-if-changed=../../platform/RemoteAudio.h");
    println!("cargo:rerun-if-changed=../../platform/VoiceFormat.h");
    println!("cargo:rerun-if-changed=../../platform/macos/app");
    println!("cargo:rerun-if-changed=../../platform/macos/m0/Signal.h");
    println!("cargo:rerun-if-changed=../../platform/windows/app");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            cc::Build::new()
                .file("../../platform/macos/app/Native.m")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .flag("-Werror")
                .compile("mote_native");
            for name in [
                "AppKit",
                "UniformTypeIdentifiers",
                "CoreFoundation",
                "IOKit",
                "CoreBluetooth",
                "ApplicationServices",
                "Security",
                "AVFoundation",
                "CoreMedia",
                "AudioToolbox",
                "CoreAudio",
            ] {
                println!("cargo:rustc-link-lib=framework={name}");
            }
        }
        Ok("windows") => {
            cc::Build::new()
                .cpp(true)
                .file("../../platform/windows/app/Native.cpp")
                .file("../../platform/windows/app/DeviceKeys.cpp")
                .flag("/std:c++20")
                .flag("/utf-8")
                .flag("/EHsc")
                .flag("/permissive-")
                .compile("mote_native");
            for name in [
                "user32",
                "gdi32",
                "psapi",
                "comctl32",
                "wtsapi32",
                "advapi32",
                "shell32",
                "comdlg32",
                "hid",
                "ole32",
                "windowsapp",
                "winmm",
                "cfgmgr32",
                "sapi",
                "uuid",
                "oleaut32",
            ] {
                println!("cargo:rustc-link-lib={name}");
            }
        }
        _ => {}
    }
}
