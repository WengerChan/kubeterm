// Pass 1: 批量绘制单元格背景、选区、光标与圆角弹层（TriangleStrip 4 顶点实例化）

cbuffer ViewportCB : register(b0) {
    float2 viewportSize;
    float2 _pad;
};

struct VSInput {
    uint vertexID : SV_VertexID;
    // Per-instance attributes (InputSlot 1, D3D11_INPUT_PER_INSTANCE_DATA)
    float2 pos          : INST_POS;
    float2 size         : INST_SIZE;
    float4 color        : INST_COLOR;
    float  cornerRadius : INST_RADIUS;
};

struct PSInput {
    float4 position     : SV_Position;
    float4 color        : COLOR0;
    float2 localPos     : TEXCOORD0;
    float2 rectSize     : TEXCOORD1;
    float  cornerRadius : TEXCOORD2;
};

PSInput VSMain(VSInput input) {
    // 0:(0,0), 1:(1,0), 2:(0,1), 3:(1,1)
    float2 unit = float2(input.vertexID & 1, (input.vertexID >> 1) & 1);
    float2 pixelPos = input.pos + unit * input.size;

    // 像素坐标 -> NDC [-1, 1]，Y 轴翻转
    float2 ndc = (pixelPos / viewportSize) * float2(2.0, -2.0) + float2(-1.0, 1.0);

    PSInput output;
    output.position     = float4(ndc, 0.0, 1.0);
    output.color        = input.color;
    output.localPos     = unit * input.size;
    output.rectSize     = input.size;
    output.cornerRadius = input.cornerRadius;
    return output;
}

float4 PSMain(PSInput input) : SV_Target {
    if (input.cornerRadius <= 0.001) {
        return input.color;
    }
    // 2D 圆角矩形 SDF 抗锯齿
    float2 halfSize = input.rectSize * 0.5;
    float2 p = abs(input.localPos - halfSize) - (halfSize - input.cornerRadius);
    float dist = length(max(p, 0.0)) + min(max(p.x, p.y), 0.0) - input.cornerRadius;
    float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);
    return float4(input.color.rgb, input.color.a * alpha);
}
