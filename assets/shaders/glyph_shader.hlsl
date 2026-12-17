// Pass 2: 从 R8_UNORM 字形图集单次 DrawInstanced 绘制整屏文字（支持 Gamma 锐化混合）

cbuffer ViewportCB : register(b0) {
    float2 viewportSize;
    float  gammaPower;
    float  _pad;
};

Texture2D<float> glyphAtlas : register(t0);
SamplerState     linearSamp : register(s0);

struct VSInput {
    uint vertexID : SV_VertexID;
    // Per-instance attributes (InputSlot 1)
    float2 pos   : INST_POS;
    float2 size  : INST_SIZE;
    float4 uv    : INST_UV;    // (u0, v0, u1, v1)
    float4 color : INST_COLOR;
};

struct PSInput {
    float4 position : SV_Position;
    float2 uv       : TEXCOORD0;
    float4 color    : COLOR0;
};

PSInput VSMain(VSInput input) {
    float2 unit = float2(input.vertexID & 1, (input.vertexID >> 1) & 1);
    float2 pixelPos = input.pos + unit * input.size;
    float2 ndc = (pixelPos / viewportSize) * float2(2.0, -2.0) + float2(-1.0, 1.0);

    PSInput output;
    output.position = float4(ndc, 0.0, 1.0);
    output.uv       = lerp(input.uv.xy, input.uv.zw, unit);
    output.color    = input.color;
    return output;
}

float4 PSMain(PSInput input) : SV_Target {
    float coverage = glyphAtlas.Sample(linearSamp, input.uv);
    float g = (gammaPower > 0.1) ? gammaPower : 1.0;
    coverage = pow(saturate(coverage), 1.0 / g);
    return float4(input.color.rgb, input.color.a * coverage);
}
