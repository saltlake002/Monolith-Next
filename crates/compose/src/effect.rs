//! Minimal effect graph nodes for `CompositionEffectFactory`: the compositor only needs to be
//! told which Direct2D effect it is and what its properties are.
use windows::core::*;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::Graphics::Direct2D::*;

pub enum Value {
    F32(f32),
    U32(u32),
    Bool(bool),
    Matrix5x4([f32; 20]),
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
pub struct Effect {
    id: GUID,
    values: Vec<Value>,
    source: IGraphicsEffectSource,
}

impl Effect {
    pub fn saturation(source: IGraphicsEffectSource, amount: f32) -> IGraphicsEffect {
        Effect { id: CLSID_D2D1Saturation, values: vec![Value::F32(amount)], source }.into()
    }
    pub fn blur(source: IGraphicsEffectSource, sigma: f32) -> IGraphicsEffect {
        // Deviation, optimisation (balanced), border (hard: no transparent edge creeping in).
        Effect { id: CLSID_D2D1GaussianBlur, values: vec![Value::F32(sigma), Value::U32(1), Value::U32(1)], source }.into()
    }
    /// Compress blinding highlights and lift crushed shadows in the blurred backdrop (Apple-style vibrancy matrix).
    pub fn color_matrix(source: IGraphicsEffectSource, scale: f32, bias: f32) -> IGraphicsEffect {
        let mut m = [0.0_f32; 20];
        m[0] = scale;
        m[5] = scale;
        m[10] = scale;
        m[15] = 1.0;
        m[16] = bias;
        m[17] = bias;
        m[18] = bias;
        // Prop 0: 5x4 matrix, Prop 1: premultiplied alpha (1), Prop 2: clamp output (true).
        Effect { id: CLSID_D2D1ColorMatrix, values: vec![Value::Matrix5x4(m), Value::U32(1), Value::Bool(true)], source }.into()
    }
}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}
impl IGraphicsEffectSource_Impl for Effect_Impl {}
impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.values.len() as u32)
    }
    fn GetProperty(&self, i: u32) -> Result<IPropertyValue> {
        match self.values.get(i as usize) {
            Some(Value::F32(v)) => PropertyValue::CreateSingle(*v)?.cast(),
            Some(Value::U32(v)) => PropertyValue::CreateUInt32(*v)?.cast(),
            Some(Value::Bool(v)) => PropertyValue::CreateBoolean(*v)?.cast(),
            Some(Value::Matrix5x4(m)) => PropertyValue::CreateSingleArray(m)?.cast(),
            None => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, _: u32) -> Result<IGraphicsEffectSource> {
        Ok(self.source.clone())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
    use windows::UI::Composition::{CompositionEffectSourceParameter, Compositor};

    #[test]
    fn compositor_compiles_saturation_and_color_matrix_chain() -> Result<()> {
        let opts = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let _dq = unsafe { std::mem::ManuallyDrop::new(CreateDispatcherQueueController(opts)?) };
        let c = Compositor::new()?;
        let src = CompositionEffectSourceParameter::Create(h!("behind"))?;
        let sat = Effect::saturation(src.cast::<IGraphicsEffectSource>()?, 1.56);
        let toned = Effect::color_matrix(sat.cast::<IGraphicsEffectSource>()?, 0.46, 0.036);
        let factory = c.CreateEffectFactory(&toned)?;
        let _brush = factory.CreateBrush()?;
        Ok(())
    }
}
