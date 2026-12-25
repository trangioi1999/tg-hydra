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
// 1 the agent: a head whose face is a prompt
show('linear-gradient(160deg,#3B7BFF,#1238B8)',s=>{
 const g=new T.Group(),w=M('#F3F5FA'),o=M('#FF7A12'),am=G('#FFA01A')
 g.add(box(3.1,2.5,2.2,.9,w,[0,-.05,0]),box(2.5,1.68,1,.42,M('#0A0D15',{roughness:.1}),[0,-.08,.72]))
 const p=prompt(1.02,.115,am);p.position.set(-.02,-.06,1.24);g.add(p,halo('#FF9A1A',3,[0,-.06,1.35],.32))
 for(const x of[-1,1])g.add(mesh(new RB(.42,1.1,1.1,10,.2),o,[x*1.62,-.05,0]))
 g.add(mesh(new T.CylinderGeometry(.08,.08,.5,24),w,[0,1.4,0]),mesh(new T.SphereGeometry(.24,48,48),am,[0,1.74,0]),halo('#FF9A1A',1.5,[0,1.74,.1],.55))
 g.rotation.set(.12,-.36,.05);g.position.y=-.26;g.scale.setScalar(1.08);s.add(g)
 const l=new T.PointLight('#8FB6FF',30);l.position.set(4,-1,2);s.add(l)},[0,.4,10.2])
// 2 the relay: one way in, three ways out, one alight
show('linear-gradient(160deg,#2B3348,#0B0E16)',s=>{
 const g=new T.Group(),dim=M('#6F7F9E',{metalness:.6,roughness:.28}),am=G('#FFA01A'),blue=M('#2F6BFF')
 const out=(y,m,e)=>g.add(tube([V(.8,y*.42),V(1.15,y*.42),V(1.5,y*.75),V(1.8,y),V(2.1,y)],.15,m),mesh(new T.SphereGeometry(.36,64,64),e,[2.12,y,0]))
 out(1.42,am,am);out(0,dim,blue);out(-1.42,dim,blue)
 g.add(tube([V(-2.1,0),V(-1.7,0),V(-1.3,0),V(-.9,0)],.15,am),mesh(new T.SphereGeometry(.36,64,64),M('#F3F5FA'),[-2.12,0,0]))
 g.add(box(2.3,2.3,1.5,.58,M('#F3F5FA'),[-.1,0,0]),box(1.8,1.8,.7,.32,M('#0A0D15',{roughness:.1}),[-.1,0,.52]))
 const c=stroke([V(-.36,.46),V(.14,0),V(-.36,-.46)],.135,am);c.position.set(0,0,.9);g.add(c,halo('#FF9A1A',2.4,[-.1,0,1],.35),halo('#FF9A1A',2.2,[2.12,1.42,.1],.55))
 g.rotation.set(.14,-.26,0);g.scale.setScalar(.92);g.position.x=-.12;s.add(g)
 const l=new T.PointLight('#FFA030',10);l.position.set(2.2,2.6,2);s.add(l)},[0,.2,12.6],25)
// 3 the key that calls the agent
show('linear-gradient(160deg,#FF9A3D,#E8480C)',s=>{
 const g=new T.Group(),cap=new RB(2.9,1.5,2.9,12,.42),a=cap.attributes.position
 for(let i=0;i<a.count;i++){const k=1-.15*(a.getY(i)+.75)/1.5;a.setX(i,a.getX(i)*k);a.setZ(i,a.getZ(i)*k)}cap.computeVertexNormals()
 g.add(box(3.6,.8,3.6,.38,M('#141822',{roughness:.3}),[0,-.95,0]),box(3.04,.2,3.04,.09,G('#FFB52E'),[0,-.52,0]),mesh(cap,M('#F8F4EC',{roughness:.42}),[0,.28,0]))
 const p=prompt(1.2,.13,M('#141822',{roughness:.3}));p.rotation.x=-Math.PI/2;p.position.set(-.02,1.0,0);g.add(p)
 g.rotation.y=.3;g.scale.setScalar(.9);g.position.y=.22;s.add(g)},[0,9.6,6.6],24)
