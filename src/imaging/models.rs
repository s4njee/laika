//! Pinned, verified local inference assets shared by desktop image-analysis features.

use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use sha2::{Digest, Sha256};
use tract::prelude::*;

use crate::{
    network::{Network, Request},
    storage::Store,
};

pub(crate) const HOST: &str = "media.githubusercontent.com";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Model {
    YuNet,
    SFace,
    MobileNet,
    SuperResolution,
    Denoise,
}

impl Model {
    pub(crate) const PEOPLE: [Self; 2] = [Self::YuNet, Self::SFace];
    pub(crate) const ALL: [Self; 5] = [
        Self::YuNet,
        Self::SFace,
        Self::MobileNet,
        Self::SuperResolution,
        Self::Denoise,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::YuNet => "YuNet face detection",
            Self::SFace => "SFace face matching",
            Self::MobileNet => "MobileNetV2 photo similarity",
            Self::SuperResolution => "Sub-pixel CNN super resolution",
            Self::Denoise => "NAFNet photo denoising",
        }
    }

    pub(crate) fn license(self) -> &'static str {
        match self {
            Self::YuNet | Self::Denoise => "MIT",
            Self::SFace | Self::MobileNet | Self::SuperResolution => "Apache-2.0",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::YuNet => "face_detection_yunet_2023mar.onnx",
            Self::SFace => "face_recognition_sface_2021dec.onnx",
            Self::MobileNet => "mobilenetv2-7.onnx",
            Self::SuperResolution => "super-resolution-10.onnx",
            Self::Denoise => "denoise-nafnet.dtmodel",
        }
    }

    pub(crate) fn url(self) -> url::Url {
        let dir = match self {
            Self::YuNet => "face_detection_yunet",
            Self::SFace => "face_recognition_sface",
            Self::MobileNet => {
                return format!("https://{HOST}/media/onnx/models/c5cae0f1942c8d7727372c7b1f6b485aa39e4421/validated/vision/classification/mobilenet/model/{}", self.file())
                    .parse().expect("fixed model URL");
            }
            Self::SuperResolution => {
                return format!("https://{HOST}/media/onnx/models/c5cae0f1942c8d7727372c7b1f6b485aa39e4421/validated/vision/super_resolution/sub_pixel_cnn_2016/model/{}", self.file())
                    .parse().expect("fixed model URL");
            }
            Self::Denoise => {
                return format!("https://github.com/darktable-org/darktable-ai/releases/download/release-5.8.0/{}", self.file())
                    .parse().expect("fixed model URL");
            }
        };
        format!("https://{HOST}/media/opencv/opencv_zoo/47534e27c9851bb1128ccc0102f1145e27f23f98/models/{dir}/{}", self.file())
            .parse().expect("fixed model URL")
    }

    pub(crate) fn uses_release_asset(self) -> bool {
        self == Self::Denoise
    }

    pub(crate) fn bytes(self) -> usize {
        match self {
            Self::YuNet => 232_589,
            Self::SFace => 38_696_353,
            Self::MobileNet => 14_246_826,
            Self::SuperResolution => 240_078,
            Self::Denoise => 108_413_592,
        }
    }

    fn checksum(self) -> &'static str {
        match self {
            Self::YuNet => "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
            Self::SFace => "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
            Self::MobileNet => "c1c513582d56afceff8516c73804e484c81c6a830712ab6d682253f4a3cd042f",
            Self::SuperResolution => {
                "85f36ff88cc504a24af5e0602148bc56a8aa09a58eca8c0da2756f3e8186035e"
            }
            Self::Denoise => "a418e4971d79a6be09b0423a664b4f6b4ceb601538ed75c8164a65d58b20eac6",
        }
    }

    pub(crate) fn path(self, folder: &Path) -> PathBuf {
        folder.join(self.file())
    }

    pub(crate) fn installed(self, folder: &Path) -> bool {
        self.path(folder)
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == self.bytes() as u64)
    }

    fn verify(self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() == self.bytes() && format!("{:x}", Sha256::digest(bytes)) == self.checksum()
        {
            Ok(())
        } else {
            Err(format!(
                "{} failed its integrity check. Delete it in Settings → Models and download it again.",
                self.label()
            ))
        }
    }

    pub(crate) fn download(self, network: &Network, cancel: &AtomicBool) -> Result<(), String> {
        use std::io::Write;

        let request = Request::Model {
            model: self,
            approved: true,
            cancel,
        };
        let response = network.get(request).map_err(|error| error.to_string())?;
        self.verify(&response.body)?;
        let _gate = Store::Models.gate();
        if !network.still_current(&response, request) {
            return Err("Permission to download local models changed.".into());
        }
        let folder = Store::Models.app_dir();
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let mut file = tempfile::Builder::new()
            .prefix(".laika-move-model-")
            .tempfile_in(&folder)
            .map_err(|error| error.to_string())?;
        file.write_all(&response.body)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|error| error.to_string())?;
        if !network.still_current(&response, request) {
            return Err("Permission to download local models changed.".into());
        }
        file.persist(self.path(&folder))
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub(crate) fn delete(self) -> Result<(), String> {
        let _gate = Store::Models.gate();
        match std::fs::remove_file(self.path(&Store::Models.app_dir())) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn read(self, folder: &Path) -> Result<Vec<u8>, String> {
        let bytes = {
            let _gate = Store::Models.gate();
            if !self.installed(folder) {
                return Err(format!(
                    "{} is missing. Open its feature to download it.",
                    self.label()
                ));
            }
            std::fs::read(self.path(folder)).map_err(|error| error.to_string())?
        };
        self.verify(&bytes)?;
        Ok(bytes)
    }

    pub(super) fn load(self, folder: &Path, edge: usize) -> Result<Runnable, String> {
        self.load_with_channels(folder, edge, 3)
    }

    pub(super) fn load_with_channels(
        self,
        folder: &Path,
        edge: usize,
        channels: usize,
    ) -> Result<Runnable, String> {
        let mut bytes = self.read(folder)?;
        if self == Self::Denoise {
            use std::io::{Cursor, Read};
            const SIZE: u64 = 117_341_957;
            let unpack = || -> Result<Vec<u8>, String> {
                let mut archive =
                    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
                let model = archive
                    .by_name("denoise-nafnet/model.onnx")
                    .map_err(|e| e.to_string())?;
                let mut onnx = Vec::new();
                model
                    .take(SIZE + 1)
                    .read_to_end(&mut onnx)
                    .map_err(|e| e.to_string())?;
                if onnx.len() as u64 != SIZE {
                    return Err("Unexpected denoise model size".into());
                }
                Ok(onnx)
            };
            bytes = unpack()?;
        }
        let prepare = || {
            let mut model = onnx()?.load_buffer(&bytes)?;
            model.set_input_fact(0, format!("1,{channels},{edge},{edge},f32").as_str())?;
            runtime_for_name("cpu")?.prepare(model.into_model()?)
        };
        prepare().map_err(|error| format!("Couldn’t load {}: {error:#}", self.label()))
    }
}
