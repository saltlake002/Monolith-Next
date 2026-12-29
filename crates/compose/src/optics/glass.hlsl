// Integer separable blur matches the software path's four fractional bits.
// Raw desktop bytes and all three blurred levels are BGR. Output is premultiplied RGBA.
Texture2D<uint4> source : register(t0);
Texture2D<uint4> middle : register(t1);
Texture2D<uint4> deep : register(t2);
Texture2D<uint4> rays : register(t3);
RWTexture2D<uint4> target : register(u0);

cbuffer Params : register(b0) {
    uint radius, vertical, firstPass, lastPass;
    float saturation, exposure, bias, knee;
    float ceiling;
};

[numthreads(16,16,1)]
void blur(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    source.GetDimensions(w,h);
    if (id.x >= w || id.y >= h) return;
    int2 p = int2(id.xy);
    int2 stepBy = vertical != 0 ? int2(0,1) : int2(1,0);
    uint3 sum = 0;
    [loop] for (int i = -int(radius); i <= int(radius); i++) {
        int2 q = clamp(p + stepBy*i, int2(0,0), int2(w,h)-1);
        sum += source[q].xyz;
    }
    if (firstPass != 0) sum *= 16;
    uint3 value = (sum + radius) / (2*radius+1);
    if (lastPass != 0) value = (value+8)/16;
    target[p] = uint4(value,255);
}

float channel(Texture2D<uint4> tex, int2 pos, int2 limit, uint c) {
    uint2 q = uint2(clamp(pos,int2(0,0),limit));
    uint2 p = q >> 4;
    uint2 f = q & 15;
    uint a = tex[p][c]*(16-f.x) + tex[p+uint2(1,0)][c]*f.x;
    uint b = tex[p+uint2(0,1)][c]*(16-f.x) + tex[p+uint2(1,1)][c]*f.x;
    return (a*(16-f.y) + b*f.y) * (1.0/256.0);
}

float3 disperse(Texture2D<uint4> tex, int2 p, int2 d, int2 limit) {
    float3 res;
    if (d.x == 0 && d.y == 0) {
        res = float3(channel(tex,p,limit,0),channel(tex,p,limit,1),channel(tex,p,limit,2));
    } else {
        int2 h = int2(float2(d) * 0.5);
        float b = channel(tex,p,limit,0)*0.08 + channel(tex,p+h,limit,0)*0.34 + channel(tex,p+d,limit,0)*0.58;
        float g = channel(tex,p-h,limit,1)*0.20 + channel(tex,p,limit,1)*0.60 + channel(tex,p+h,limit,1)*0.20;
        float r = channel(tex,p-d,limit,2)*0.58 + channel(tex,p-h,limit,2)*0.34 + channel(tex,p,limit,2)*0.08;
        res = float3(b,g,r);
    }
    return res;
}

float luminance(float3 bgr) {
    return (0.2126*bgr.z + 0.7152*bgr.y + 0.0722*bgr.x) * (1.0/255.0);
}

int grey(int3 p) { return (p.x+2*p.y+p.z)/4; }

[numthreads(16,16,1)]
void lens(uint3 id : SV_DispatchThreadID) {
    uint w,h;
    rays.GetDimensions(w,h);
    if (id.x >= w || id.y >= h) return;
    uint4 tap = rays[id.xy];
    uint mask = tap.z >> 16;
    if (!mask) { target[id.xy] = 0; return; }
    source.GetDimensions(w,h);
    int2 limit = (int2(w,h)-2)*16;
    int2 p = int2(tap.x & 65535, tap.x >> 16);
    int2 d = int2(tap.y & 255, (tap.y >> 8) & 255)-128;
    float mixAmount = ((tap.y >> 16) & 255)*(2.0/255.0);
    if (any(d != 0)) {
        int2 at = min(p,limit) >> 4;
        int3 blurred = int3(middle[at].rgb);
        int neutral = clamp(64 - (max(max(blurred.x,blurred.y),blurred.z)-min(min(blurred.x,blurred.y),blurred.z)),0,32);
        if (neutral > 0) {
            int base = grey(blurred);
            int edge = abs(grey(source[at].rgb)-base);
            edge = max(edge,abs(grey(source[clamp(p+d,0,limit)>>4].rgb)-base));
            edge = max(edge,abs(grey(source[clamp(p-d,0,limit)>>4].rgb)-base));
            int attenuation = clamp(edge-12,0,80)*neutral/32;
            d = d * (256 - 3*attenuation) / 256;
            mixAmount = max(mixAmount,attenuation*0.008);
        }
    }
    float3 col;
    if (mixAmount <= 0.01) col = disperse(source,p,d,limit);
    else if (mixAmount < 1.0) col = lerp(disperse(source,p,d,limit),disperse(middle,p,d,limit),mixAmount);
    else if (mixAmount >= 1.99) col = disperse(deep,p,d,limit);
    else col = lerp(disperse(middle,p,d,limit),disperse(deep,p,d,limit),mixAmount-1.0);

    float caustic = (tap.z & 255)*(1.0/128.0);
    float lum = luminance(col);
    float mapped = (lum*exposure + bias)*caustic;
    if (mapped > knee) {
        float span = max(ceiling-knee,0.08);
        float over = mapped-knee;
        mapped = knee + span*(over/(over+span*0.90));
    }
    float gain = saturation*exposure*(0.82+0.18*caustic);
    float3 transmitted = saturate(mapped+(col*(1.0/255.0)-lum)*gain)*255.0;
    float obsidian = (tap.y >> 24)*(1.0/255.0);
    float3 body = transmitted*(1.0-obsidian)+float3(5,3,3)*obsidian;
    float rim = ((tap.z >> 8) & 255)*(1.0/255.0);
    float strength = min(0.42,rim*(0.24+0.86*sqrt(luminance(body))));
    float3 crest = min(body*1.42,255.0)*0.45+255.0*0.55;
    float3 lit = clamp(lerp(body,crest,strength),0.0,255.0);
    target[id.xy] = uint4(min(floor(lit.zyx*(mask*(1.0/255.0))+0.5),float(mask)),mask);
}
