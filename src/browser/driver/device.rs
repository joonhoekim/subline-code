//! The size a page believes it is shown at.
use super::{ACTION, Browser};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct View {
    width: u32,
    height: u32,
    scale: f64,
    mobile: bool,
    agent: Option<String>,
}

const IPHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const IPAD: &str = "Mozilla/5.0 (iPad; CPU OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const ANDROID: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

type Device = (&'static str, u32, u32, f64, Option<&'static str>);
const DEVICES: &[Device] = &[
    ("iphone-se", 375, 667, 2.0, Some(IPHONE)),
    ("iphone-15", 393, 852, 3.0, Some(IPHONE)),
    ("iphone-15-pro-max", 430, 932, 3.0, Some(IPHONE)),
    ("ipad", 820, 1180, 2.0, Some(IPAD)),
    ("pixel-8", 412, 915, 2.625, Some(ANDROID)),
    ("galaxy-s23", 360, 780, 3.0, Some(ANDROID)),
    ("laptop", 1366, 768, 1.0, None),
    ("desktop", 1920, 1080, 1.0, None),
];

impl View {
    /// `390x844` or the name of a device.
    pub(crate) fn parse(size: &str, scale: Option<f64>, mobile: bool) -> Result<Self> {
        let known = DEVICES
            .iter()
            .find(|(name, ..)| name.eq_ignore_ascii_case(size));
        let mut view = if let Some(&(_, width, height, scale, agent)) = known {
            Self {
                width,
                height,
                scale,
                mobile: agent.is_some(),
                agent: agent.map(str::to_owned),
            }
        } else {
            let Some((width, height)) = size
                .split_once(['x', 'X', '×'])
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            else {
                let names: Vec<_> = DEVICES.iter().map(|d| d.0).collect();
                bail!(
                    "expected a size such as 390x844, reset or one of {}",
                    names.join(", ")
                );
            };
            Self {
                width,
                height,
                scale: 1.0,
                mobile,
                agent: None,
            }
        };
        view.scale = scale.unwrap_or(view.scale);
        view.mobile |= mobile;
        ensure!(
            (50..=8000).contains(&view.width) && (50..=8000).contains(&view.height),
            "expected a width and height from 50 to 8000"
        );
        ensure!(
            (0.5..=4.0).contains(&view.scale),
            "expected a scale from 0.5 to 4"
        );
        Ok(view)
    }
}

impl Browser {
    /// Applies to the current tab until it is reset or closed.
    pub(in crate::browser) fn viewport(&mut self, view: Option<View>) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        self.ready()?;
        if let Some(v) = &view {
            self.page(
                "Emulation.setDeviceMetricsOverride",
                json!({"width": v.width, "height": v.height, "deviceScaleFactor": v.scale,
                    "mobile": v.mobile}),
                deadline,
            )?;
        } else {
            self.page("Emulation.clearDeviceMetricsOverride", json!({}), deadline)?;
        }
        let mobile = view.as_ref().is_some_and(|v| v.mobile);
        self.page(
            "Emulation.setTouchEmulationEnabled",
            json!({"enabled": mobile, "maxTouchPoints": if mobile { 5 } else { 1 }}),
            deadline,
        )?;
        let screen = view
            .as_ref()
            .filter(|v| v.mobile)
            .map(|v| (f64::from(v.width), f64::from(v.height)));
        let agent = view.and_then(|v| v.agent);
        let changed = agent.is_some();
        self.page(
            "Emulation.setUserAgentOverride",
            json!({"userAgent": agent.unwrap_or_default()}),
            deadline,
        )?;
        let main = self.main()?;
        let page = self.ask(&main, "page", &[], deadline)?;
        let side = |i: usize| page["seen"][i].as_f64().context("missing page size");
        let (mut width, mut height) = (side(0)?, side(1)?);
        let mut note = String::new();
        if let Some((w, h)) = screen.filter(|(w, _)| *w != width) {
            // A phone draws such a page wide and small.
            note = format!(" The page sets no width for phones and is laid out {width} wide.");
            (width, height) = (w, h);
        }
        Ok(format!(
            "The screen is {width}x{height} at scale {}.{note}{}",
            page["scale"],
            if changed {
                " Reload for a server that looks at the browser's name."
            } else {
                ""
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_devices() {
        let view = View::parse("390x844", None, false).unwrap();
        assert_eq!((view.width, view.height, view.mobile), (390, 844, false));
        let phone = View::parse("iPhone-15", Some(1.0), false).unwrap();
        assert!(phone.mobile && phone.agent.is_some() && phone.scale == 1.0);
        for bad in ["", "390", "390x", "0x10", "9000x10", "nokia"] {
            assert!(View::parse(bad, None, false).is_err(), "{bad}");
        }
        assert!(View::parse("390x844", Some(f64::NAN), false).is_err());
    }
}
