mod native;

use crate::browser::Browser;
use glow::HasContext;
use sdl2::{
    event::{Event, WindowEvent},
    video::GLProfile,
};
use std::{error::Error, path::Path, sync::Arc};

struct EngineReady;

pub(crate) fn run(
    engine: Option<&Path>,
    initial_url: Option<String>,
    home: String,
) -> Result<(), Box<dyn Error>> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let attrs = video.gl_attr();
    attrs.set_context_profile(GLProfile::Core);
    attrs.set_context_version(3, 3);
    attrs.set_double_buffer(true);
    let mut window = video
        .window("Surfer", 1168, 760)
        .position_centered()
        .opengl()
        .resizable()
        .allow_highdpi()
        .build()?;
    window.set_minimum_size(560, 400)?;
    let context = window.gl_create_context()?;
    window.gl_make_current(&context)?;
    let _ = video.gl_set_swap_interval(sdl2::video::SwapInterval::VSync);
    // SDL keeps this OpenGL context current throughout the presentation loop.
    let gl = Arc::new(unsafe {
        glow::Context::from_loader_function(|name| video.gl_get_proc_address(name).cast())
    });
    let renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
    eprintln!(
        "Surfer | SDL {} | OpenGL {renderer}",
        video.current_video_driver()
    );
    let mut native = native::Native::new(gl)?;
    let mut pump = sdl.event_pump()?;
    let events = sdl.event()?;
    events.register_custom_event::<EngineReady>()?;
    let sender = events.event_sender();
    let mut browser = Browser::new(engine, initial_url, home, move || {
        let _ = sender.push_custom_event(EngineReady);
    });
    let mouse = sdl.mouse();
    let keyboard = sdl.keyboard();
    video.text_input().start();

    loop {
        browser.receive();
        let (width, height) = window.drawable_size();
        if width > 0 && height > 0 && !window.is_minimized() {
            native.draw(&window, &video, &mouse, &mut browser);
            window.gl_swap_window();
        }
        let event = match native.wait() {
            Some(ms) if !window.is_minimized() => pump.wait_event_timeout(ms),
            _ => Some(pump.wait_event()),
        };
        for event in event.into_iter().chain(pump.poll_iter()) {
            if matches!(
                event,
                Event::Quit { .. }
                    | Event::Window {
                        win_event: WindowEvent::Close,
                        ..
                    }
            ) {
                return Ok(());
            }
            if event.as_user_event_type::<EngineReady>().is_none() {
                native.event(&event, keyboard.mod_state(), &video);
            }
        }
    }
}
