use cpal::platform::{Device, Host};

use crate::core::audio_controllers::cpal::CpalBackend;
use crate::core::thread_messages::DeviceListItem;

pub fn get_any_backend() -> Box<dyn AudioBackend> {
    Box::new(CpalBackend {})
}

pub trait AudioBackend {
    fn list_devices(&mut self, host: &Host) -> Vec<DeviceListItem>;

    fn set_device(&mut self, host: &Host, inner_name: &str) -> Device;
}
