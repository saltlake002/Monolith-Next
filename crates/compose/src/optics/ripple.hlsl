// Sample the desktop once per gesture. Coordinates and wave widths are in DIPs.
// The source is BGRA, the compositor consumes premultiplied RGBA.
Texture2D<uint4> background : register(t0);
RWTexture2D<uint4> outputImage : register(u0);
cbuffer Wave : register(b0) {
    float2 patchSize; float kind, time;
    float2 origin, extent;
    float radius, energy, carry, live;
};
float ease(float t) { float u=1-saturate(t); return 1-u*u*u; }
float ramp(float t) { return smoothstep(0,1,t); }
float sq(float x) { return x*x; }

float3 tap(float2 p, int2 last) {
    p=clamp(p,0,float2(last));
    int2 a=int2(p), b=min(a+1,last);
    float2 f=frac(p);
    return lerp(lerp(float3(background[a].zyx),float3(background[int2(b.x,a.y)].zyx),f.x),
                lerp(float3(background[int2(a.x,b.y)].zyx),float3(background[b].zyx),f.x),f.y)/255.0;
}
float3 bend(float2 p, float2 offset, int2 last) {
    p+=offset;
    float2 d=offset*0.50;
    float3 a=tap(p-d,last), b=tap(p-d*0.5,last), c=tap(p,last), e=tap(p+d*0.5,last), f=tap(p+d,last);
    return float3(dot(float3(a.r,b.r,c.r),float3(0.66,0.28,0.06)),
                  dot(float3(b.g,c.g,e.g),float3(0.15,0.70,0.15)),
                  dot(float3(c.b,e.b,f.b),float3(0.06,0.28,0.66)));
}
float3 boostPrism(float3 rgb, float amount) {
    float lum = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    return saturate(lum + (rgb - lum) * (1.0 + amount));
}
float4 premul(float3 col,float a) {return float4(saturate(col)*a,a);}
float4 dwell(float2 p,float2 scale,int2 last,float mask,float t) {
    float e=ease(t);
    float2 u=p/float2(max(46.0,extent.x*(0.26+0.30*e)),24+18*e);
    float rho=length(u);
    if (rho>1.75 || e<=0.002) return 0;
    mask*=1-ramp((rho-1.02)/0.73);
    float dome=exp(-0.825*rho*rho), rim=exp(-sq((rho-0.85)/0.18));
    float fil=exp(-u.x*u.x*1.4-p.y*p.y*0.25)*0.62*e;
    float spec=rim*0.24*e;
    if (!live) return min(fil*0.9+spec*0.7,0.5)*mask;
    float activity=dome*2.4*e+rim*1.8*e+fil*2.2;
    float gate=ramp(activity/0.36)*mask;
    float2 n=u/max(rho,0.0001);
    float slope=rho*dome*e;
    float2 offset=float2(n.x,n.y*0.7+0.3)*slope*11.5*gate;
    float3 rgb=boostPrism(bend((p+origin)*scale-0.5,offset*scale,last),min(slope*gate*1.4,1.0)*0.40);
    return premul(rgb*(1+0.12*dome*e*gate)+min((fil+spec)*mask,0.55),ramp(activity/0.28)*mask);
}
float4 wave(float2 p,float2 scale,int2 last,float mask,bool land) {
    float t=time, e=ease(t);
    float env=ramp(t/(land?0.07:0.08))*pow(saturate(1-ramp((t-(land?0.12:0.14))/(land?0.88:0.86))),1.3)*energy;
    if(env<=0.001) return 0;
    float t2=saturate((t-(land?0.16:0.15))/(land?0.84:0.85));
    float env2=ramp(t2/0.14)*(1-ramp((t2-(land?0.12:0.14))/(land?0.88:0.86)))*(land?0.45:0.42)*energy;
    float rho,flash;
    float2 n;
    if(land) {
        float2 q=abs(p)-extent*0.5+radius;
        float sdf=length(max(q,0))+min(max(q.x,q.y),0)-radius;
        mask*=ramp((sdf+1.5)/2.5);
        if(mask<=0.002) return 0;
        float d=max(sdf,0);
        rho=d/52;
        n=sign(p)*(all(q>0)?q/max(length(q),0.0001):(q.x>q.y?float2(1,0):float2(0,1)));
        flash=exp(-d*d*0.14)*(1-ramp(t/0.30))*ramp(t/0.05)*0.36;
    } else {
        float rx=kind==2?min(extent.x*0.56+110,patchSize.x*0.48):190;
        float2 u=p/float2(rx,kind==2?76:80);
        rho=length(u);
        n=u/max(rho,0.0001);
        flash=exp(-sq(p.x/(34+rx*0.88*e))*1.6-p.y*p.y*0.28)*ramp(t/0.07)*(1-ramp((t-0.08)/0.65))*energy*0.42;
    }
    float d1=land?(rho-0.02-0.92*e)/0.125:(rho-0.06-0.94*e)/0.115;
    float d2=land?(rho-0.01-0.78*ease(t2))/0.098:(rho-0.04-0.80*ease(t2))/0.092;
    float h1=exp(-0.5*d1*d1)*env,h2=exp(-0.5*d2*d2)*env2;
    float crest=min(h1+h2,1.15), slope=-d1*h1-d2*h2;
    if(crest<0.006 && abs(slope)<0.006 && flash<0.006) return 0;
    float curvature=(1-d1*d1)*h1+(1-d2*d2)*h2*0.7;
    float l=dot(float2(-0.30,-0.95),n)*slope;
    float spec=pow(max(l,0),1.55)*(land?0.28:0.30)+flash*mask;
    if(!live) return min(spec*0.85+crest*0.055,land?0.52:0.55)*mask;
    float activity=abs(slope)*3.6+crest*1.8+flash*2;
    float gate=ramp(activity/0.34)*mask;
    float3 rgb=boostPrism(bend((p+origin)*scale-0.5,n*slope*(land?14.5:16.0)*gate*scale,last),min(abs(slope)*gate,1.0)*0.40);
    float tone=(1+0.14*max(curvature,0)*gate)*(1-max(-l,0)*0.04*mask);
    return premul(rgb*tone+spec,ramp(activity/0.28)*mask);
}
[numthreads(16,16,1)]
void ripple(uint3 id:SV_DispatchThreadID) {
    uint w,h;
    outputImage.GetDimensions(w,h);
    if(id.x>=w || id.y>=h) return;
    float2 scale=float2(w,h)/patchSize;
    float2 pos=(float2(id.xy)+0.5)/scale;
    bool land=kind==3;
    float feather=land?12:16;
    float mask=ramp(pos.x/feather)*ramp((patchSize.x-pos.x)/feather)*ramp((patchSize.y-pos.y)/feather);
    if(land && carry>0) mask*=ramp(pos.y/feather);
    float4 col=0;
    if(mask>0.002) {
        float2 p=pos-origin;
        int2 last=int2(w,h)-1;
        if(kind==1) col=dwell(p,scale,last,mask,time);
        else {
            col=wave(p,scale,last,mask,land);
            if(kind==2 && carry>0) col=lerp(col,dwell(p,scale,last,mask,1),carry);
        }
    }
    outputImage[id.xy]=uint4(floor(saturate(col)*255+0.5));
}
