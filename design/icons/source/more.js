import * as T from 'three'
import {RoundedBoxGeometry as RB} from 'a/geometries/RoundedBoxGeometry.js'
import {RoomEnvironment} from 'a/environments/RoomEnvironment.js'
const M=(c,o={})=>new T.MeshPhysicalMaterial({color:c,roughness:.35,clearcoat:1,clearcoatRoughness:.15,...o})
const G=(c)=>{const m=new T.MeshPhysicalMaterial({color:new T.Color(c).multiplyScalar(.42),emissive:c,emissiveIntensity:.5,roughness:.3,envMapIntensity:.3});m.toneMapped=false;return m}
const halo=(c,size,p,o=.5)=>{const k=document.createElement('canvas');k.width=k.height=256;const x=k.getContext('2d'),g=x.createRadialGradient(128,128,0,128,128,128);g.addColorStop(0,c);g.addColorStop(.35,c+'66');g.addColorStop(1,c+'00');x.fillStyle=g;x.fillRect(0,0,256,256);const t=new T.CanvasTexture(k);t.colorSpace=T.SRGBColorSpace;const s=new T.Sprite(new T.SpriteMaterial({map:t,transparent:true,opacity:o,depthWrite:false,blending:T.AdditiveBlending,toneMapped:false}));s.scale.set(size,size,1);s.position.set(...p);return s}
const V=(x,y,z=0)=>new T.Vector3(x,y,z)
const mesh=(g,m,p=[0,0,0],r=[0,0,0])=>{const o=new T.Mesh(g,m);o.position.set(...p);o.rotation.set(...r);o.castShadow=o.receiveShadow=true;return o}
const box=(x,y,z,r,m,p,q)=>mesh(new RB(x,y,z,10,r),m,p,q)
// a rounded stroke through points
const stroke=(pts,r,m)=>{const g=new T.Group();for(let i=0;i<pts.length-1;i++){const a=pts[i],b=pts[i+1],d=b.clone().sub(a);const o=mesh(new T.CapsuleGeometry(r,d.length(),12,24),m,a.clone().add(b).multiplyScalar(.5).toArray());o.quaternion.setFromUnitVectors(V(0,1),d.normalize());g.add(o)}return g}
const prompt=(s,r,m)=>{const g=new T.Group();g.add(stroke([V(-.62*s,.42*s),V(-.16*s,0),V(-.62*s,-.42*s)],r,m),stroke([V(.12*s,-.42*s),V(.66*s,-.42*s)],r,m));return g}
const tube=(p,r,m)=>mesh(new T.TubeGeometry(new T.CatmullRomCurve3(p,false,'catmullrom',.5),80,r,24),m)
function show(bg,build,cam,fov=28){
 const d=document.createElement('div');d.className='t';d.style.background=bg;document.body.append(d)
 const R=new T.WebGLRenderer({antialias:true,alpha:true,preserveDrawingBuffer:true});R.setPixelRatio(2);R.setSize(440,440);R.toneMapping=T.ACESFilmicToneMapping;R.toneMappingExposure=1.05;R.shadowMap.enabled=true;R.shadowMap.type=T.PCFSoftShadowMap;d.append(R.domElement)
 const s=new T.Scene();s.environment=new T.PMREMGenerator(R).fromScene(new RoomEnvironment(),.03).texture;s.environmentIntensity=.55
 const k=new T.DirectionalLight('#fff',2.6);k.position.set(-4,7,6);k.castShadow=true;k.shadow.mapSize.set(2048,2048);k.shadow.radius=6;k.shadow.bias=-.0005;Object.assign(k.shadow.camera,{left:-4,right:4,top:4,bottom:-4});s.add(k)
 build(s);const c=new T.PerspectiveCamera(fov,1,.1,60);c.position.set(...cam);c.lookAt(0,0,0);R.render(s,c)}
// Mixes of Claude's crab and Kiro's ghost, all seen straight on.
const CRAB='#C8431B',SHEET='#EDEBF7',INK='#0B0B12'
const solid=(sh,d,b,m,z=0,off=-b)=>{const q=new T.ExtrudeGeometry(sh,{depth:d,bevelEnabled:true,bevelThickness:b,bevelSize:b,bevelOffset:off,bevelSegments:12,curveSegments:48});q.translate(0,0,-d/2);return mesh(q,m,[0,0,z])}
// dome on top, three scallops at the hem; w is half the width
const ghost=(w,top,hem,dip)=>{const s=new T.Shape();s.moveTo(-w,hem);s.lineTo(-w,top-w);s.absarc(0,top-w,w,Math.PI,0,true);s.lineTo(w,hem);const k=2*w/3;for(let i=0;i<3;i++){const x=w-i*k;s.bezierCurveTo(x-.1*k,hem-dip,x-.9*k,hem-dip,x-k,hem)}return s}
const eyes=(g,dx,y,z,oval,h=.62)=>{for(const x of[-dx,dx])g.add(eye(x,y,z,oval,h))}
const eye=(x,y,z,oval,h=.62)=>{const m=M(INK,{roughness:.2});if(!oval)return box(.3,h,.24,.06,m,[x,y,z]);const e=mesh(new T.SphereGeometry(1,48,48),m,[x,y,z]);e.scale.set(.2,h/2,.12);return e}
const CAM=[0,0,10.2]
const crab=()=>M(CRAB,{roughness:.5,clearcoat:.35,clearcoatRoughness:.4,envMapIntensity:.45})
const sheet=()=>M(SHEET)
const claw=(m,x,y,z,side,k=1,tilt=.12)=>{const a=new T.Shape();a.moveTo(0,-.55);a.bezierCurveTo(.6,-.55,.74,.2,.36,.68);a.quadraticCurveTo(.28,.74,.26,.64);a.bezierCurveTo(.32,.36,.22,.12,.02,.06);a.bezierCurveTo(-.16,.14,-.24,.3,-.22,.46);a.quadraticCurveTo(-.24,.56,-.32,.48);a.bezierCurveTo(-.7,.15,-.62,-.55,0,-.55)
 const o=solid(a,.4,.07,m,0,0);m.side=T.DoubleSide;o.scale.set(side*k,k,k);o.position.set(x,y,z);o.rotation.z=side*tilt;return o}
const legs=(g,m,xs,y,h=1)=>{for(const x of xs)g.add(box(.42,h,.6,.1,m,[x,y,0]))}
// 4 white ghost, crab claws
show('linear-gradient(160deg,#A66BFF,#5B21D6)',s=>{
 const g=new T.Group(),c=crab()
 g.add(solid(ghost(1.3,1.55,-1.15,.45),.7,.28,sheet()));eyes(g,.44,.3,.66,true,.8)
 for(const x of[-1,1])g.add(claw(c,x*1.66,.72,.15,x,.95),stroke([V(x*1,-.4),V(x*1.55,-.25),V(x*1.64,.3)],.19,c))
 g.position.y=.05;g.scale.setScalar(.95);s.add(g)},CAM)
// 5 the ghost with a prompt for a face
show('linear-gradient(160deg,#2B3048,#0C0D16)',s=>{
 const g=new T.Group(),c=crab(),am=G('#FFA01A')
 legs(g,c,[-1.08,-.5,.5,1.08],-1.35)
 for(const x of[-1,1])g.add(box(1,.74,.7,.14,c,[x*1.55,-.2,0]))
 g.add(solid(ghost(1.45,1.75,-1.05,.42),.7,.28,sheet()),box(2.15,1.3,.5,.24,M('#05070C',{roughness:.6,clearcoat:.25,clearcoatRoughness:.3,envMapIntensity:.15}),[0,.3,.5]))
 const p=prompt(.95,.12,am);p.position.set(-.02,.3,.8);p.traverse(o=>o.castShadow=false);g.add(p);g.scale.setScalar(1.06);s.add(g)},CAM)
// 6 hydra: three heads on one body
show('linear-gradient(160deg,#FFFFFF,#DDD6F5)',s=>{
 const g=new T.Group(),c=crab(),v=M('#6A2BE0',{roughness:.5,clearcoat:.4,envMapIntensity:.5})
 const head=(m,x,y,z,k)=>{const h=new T.Group();h.add(solid(ghost(1.05,1.25,-1.6,.4),.6,.24,m));eyes(h,.36,.25,.56,true,.66);h.position.set(x,y,z);h.scale.setScalar(k);g.add(h)}
 head(c,-1.12,-.1,-.45,.92);head(v,1.12,-.1,-.45,.92);head(sheet(),0,.3,.35,1.08)
 g.position.y=.1;s.add(g)},CAM)
// 7 the crab carrying a small ghost
show('linear-gradient(160deg,#A66BFF,#5B21D6)',s=>{
 const g=new T.Group(),c=crab()
 legs(g,c,[-1.12,-.55,.55,1.12],-1.45,.9)
 g.add(box(3.1,1.75,1.1,.2,c,[0,-.45,0]))
 for(const x of[-1,1])g.add(box(.8,.62,.7,.14,c,[x*1.7,-.45,0]))
 eyes(g,.8,-.25,.56,false,.62)
 const h=new T.Group();h.add(solid(ghost(1.05,1.25,-.75,.4),.6,.24,sheet()));eyes(h,.35,.3,.56,true,.62);h.scale.setScalar(.88);h.position.set(0,1.05,.15);g.add(h)
 g.position.y=-.05;s.add(g)},CAM)
// 8 peeking over the edge, claws up
show('linear-gradient(160deg,#FFB27A,#E4572A)',s=>{
 const g=new T.Group(),c=crab()
 g.add(solid(ghost(1.75,1.1,-3.2,.4),.7,.3,sheet()));eyes(g,.6,-.35,.68,true,1.05)
 for(const x of[-1,1])g.add(claw(c,x*1.5,-1.5,1,x,1.05,-.1))
 s.add(g)},CAM)
// 9 the crab's square body with the ghost's hem
show('linear-gradient(160deg,#2B3048,#0C0D16)',s=>{
 const g=new T.Group(),c=crab(),b=new T.Shape(),w=1.5,h=-1,k=1
 b.moveTo(-w,h);b.lineTo(-w,1);b.quadraticCurveTo(-w,1.4,-w+.4,1.4);b.lineTo(w-.4,1.4);b.quadraticCurveTo(w,1.4,w,1);b.lineTo(w,h)
 for(let i=0;i<3;i++){const x=w-i*k;b.bezierCurveTo(x-.1,h-.5,x-.9,h-.5,x-1,h)}
 g.add(solid(b,.7,.22,c));eyes(g,.62,.4,.6,false,.8)
 for(const x of[-1,1])g.add(box(.9,.7,.7,.14,c,[x*1.65,0,0]))
 g.scale.setScalar(1.08);s.add(g)},CAM)
