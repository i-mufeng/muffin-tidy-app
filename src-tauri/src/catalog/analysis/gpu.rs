//! Optional D3D11 hardware descriptor. The only shader is built into this binary.
//! One dispatch extracts an 8x8 spatial grid of mean luminance and edge energy.
use anyhow::{ensure, Context, Result};
use windows::{
    core::{s, PCSTR},
    Win32::Graphics::{
        Direct3D::{Fxc::D3DCompile, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
        Direct3D11::*,
    },
};
const CS: &[u8] = br#"
StructuredBuffer<uint> src : register(t0);
RWStructuredBuffer<float> dst : register(u0);
[numthreads(8,8,1)]
void main(uint3 cell:SV_DispatchThreadID) {
    uint y0 = cell.y * 8, x0 = cell.x * 8;
    uint l=0,gx=0,gy=0;
    for(uint y=y0;y<y0+8;++y) for(uint x=x0;x<x0+8;++x){
        uint i=y*64+x;
        int v=src[i];
        l += v;
        gx += abs(v-int(src[y*64+min(x+1,63u)]));
        gy += abs(v-int(src[min(y+1,63u)*64+x]));
    }
    uint outIdx=3*(cell.y*8+cell.x);
    dst[outIdx]=(float(l)+64)/16384.0;
    dst[outIdx+1]=gx/4096.0;
    dst[outIdx+2]=gy/4096.0;
}
"#;
const BYTES: u32 = 3 * 64 * 4;
pub(super) struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    input: ID3D11Buffer,
    output: ID3D11Buffer,
    staging: ID3D11Buffer,
}
impl Gpu {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: COM output pointers are initialized and checked. The shader and its
        // bytecode remain alive for compilation and creation. No external shader input.
        unsafe {
            let (mut device, mut ctx) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device = device.context("GPU 不可用")?;
            let ctx = ctx.context("GPU 上下文不可用")?;
            let mut code = None;
            D3DCompile(
                CS.as_ptr().cast(),
                CS.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_0"),
                0,
                0,
                &mut code,
                None,
            )?;
            let code = code.context("无法编译分析着色器")?;
            let mut shader = None;
            device.CreateComputeShader(
                std::slice::from_raw_parts(code.GetBufferPointer().cast(), code.GetBufferSize()),
                None,
                Some(&mut shader),
            )?;
            ctx.CSSetShader(shader.as_ref().context("着色器不可用")?, None);
            let buffer = |desc: D3D11_BUFFER_DESC| -> Result<ID3D11Buffer> {
                let mut b = None;
                device.CreateBuffer(&desc, None, Some(&mut b))?;
                b.context("GPU 内存不足")
            };
            let input = buffer(D3D11_BUFFER_DESC {
                ByteWidth: 64 * 64 * 4,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
                StructureByteStride: 4,
                ..Default::default()
            })?;
            let output = buffer(D3D11_BUFFER_DESC {
                ByteWidth: BYTES,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
                MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
                StructureByteStride: 4,
                ..Default::default()
            })?;
            let staging = buffer(D3D11_BUFFER_DESC {
                ByteWidth: BYTES,
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            })?;
            let (mut read, mut write) = (None, None);
            device.CreateShaderResourceView(&input, None, Some(&mut read))?;
            device.CreateUnorderedAccessView(&output, None, Some(&mut write))?;
            ensure!(read.is_some() && write.is_some(), "GPU 视图不可用");
            ctx.CSSetShaderResources(0, Some(&[read]));
            ctx.CSSetUnorderedAccessViews(0, 1, Some(&write), None);
            Ok(Self {
                device,
                ctx,
                input,
                output,
                staging,
            })
        }
    }
    pub(super) fn descriptor(&mut self, src: &image::GrayImage) -> Result<Vec<f32>> {
        let resized = image::imageops::resize(src, 64, 64, image::imageops::FilterType::Triangle);
        let data: Vec<u32> = resized.as_raw().iter().copied().map(u32::from).collect();
        ensure!(data.len() == 4096, "缩略图尺寸错误");
        let mut out = vec![0f32; (BYTES / 4) as usize];
        // SAFETY: fixed 4096 uint input and 192 float output. Map is synchronous
        // on the staging buffer. No pointer escapes the matching Unmap.
        unsafe {
            self.ctx
                .UpdateSubresource(&self.input, 0, None, data.as_ptr().cast(), 0, 0);
            self.ctx.Dispatch(1, 1, 1);
            self.ctx.CopyResource(&self.staging, &self.output);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            if !mapped.pData.is_null() {
                std::ptr::copy_nonoverlapping(
                    mapped.pData.cast::<u8>(),
                    out.as_mut_ptr().cast::<u8>(),
                    BYTES as usize,
                );
            }
            self.ctx.Unmap(&self.staging, 0);
            self.device.GetDeviceRemovedReason()?;
        }
        ensure!(
            out.iter().all(|v| v.is_finite()) && out[0] > 0.0,
            "无效的 GPU 结果"
        );
        Ok(out)
    }
}

#[test]
#[ignore = "requires a D3D11 hardware driver"]
fn hardware_descriptor() -> Result<()> {
    let mut gpu = Gpu::new()?;
    let flat = image::GrayImage::from_pixel(48, 32, image::Luma([127]));
    let out = gpu.descriptor(&flat)?;
    assert_eq!(out, [0.5, 0., 0.].repeat(64));
    let gradient = image::GrayImage::from_fn(64, 64, |x, y| image::Luma([(x + 2 * y) as u8]));
    let edges = gpu.descriptor(&gradient)?;
    assert_eq!(edges[1], 64. / 4096.);
    assert_eq!(edges[2], 128. / 4096.);
    assert_eq!(out, gpu.descriptor(&flat)?);
    Ok(())
}
