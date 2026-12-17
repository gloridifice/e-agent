precision highp float;
varying vec2 uv;
uniform sampler2D plate;
uniform vec2 size;
uniform vec4 crop;
uniform float pitch, heightFraction;
const vec3 coal=vec3(27.,26.,29.)/255.;
const vec3 raisin=vec3(48.,46.,50.)/255.;
const vec3 bark=vec3(111.,93.,99.)/255.;
const vec3 peach=vec3(255.,188.,150.)/255.;
const vec3 page=vec3(232.,229.,233.)/255.;
float grain(vec2 p){
 return fract(52.982*.000001+52.982*(fract(dot(floor(p),vec2(.06711056,.00583715)))));
}
float halftone(vec2 xy){
 vec2 rad=xy*(6.2831853/pitch);
 float tone=.5-.25*(cos(rad.x+rad.y)+cos(rad.x-rad.y));
 return mix(tone,smoothstep(.0,1.0,tone),.66);
}
float tint(float t,float screen,float amp){
 float p=clamp(.5+(t-.5)/amp,0.,1.);
 float aa=.67/pitch;
 float cut=smoothstep(screen-aa,screen+aa,p);
 return clamp(cut*smoothstep(0.,aa,p)+(1.-smoothstep(.0,aa,1.-p))*(1.-cut),0.,1.);
}
vec3 mix5(float v,float screen,vec3 a,vec3 b,vec3 c,vec3 d,vec3 e,float strength){
 vec3 l=mix(a,b,tint((v-17.)/61.,screen,strength));
 l=mix(l,c,tint((v-78.)/61.,screen,strength));
 l=mix(l,d,tint((v-139.)/45.,screen,strength));
 return mix(l,e,tint((v-184.)/21.,screen,strength));
}
void main(){
 vec2 sampleAt=(uv-crop.xy)/crop.zw;
 vec2 px=uv*size;
 float v=texture2D(plate,vec2(sampleAt.x,sampleAt.y/heightFraction)).r;
 float y=sampleAt.y;
 float s=halftone(px);
 float noise=grain(px)-.5;
 float level=v*255.+noise*2.15;
 float horizon=smoothstep(.182,.192,y);
 float spray=smoothstep(123.,162.,level-26.*(1.-smoothstep(.01,.17,y)));
 float cov=max(horizon,spray*smoothstep(.0,.022,y));
 float lower=smoothstep(.795,.939,uv.y);
 vec3 c=mix5(level,s,coal,raisin,bark,peach,page,.89);
 gl_FragColor=vec4(mix(c,coal,lower*.95),cov);
}
