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
 const R=new T.WebGLRenderer({antialias:true,alpha:true,preserveDrawingBuffer:true});R.setPixelRatio(3);R.setSize(440,440);R.toneMapping=T.ACESFilmicToneMapping;R.toneMappingExposure=1.05;R.shadowMap.enabled=true;R.shadowMap.type=T.PCFSoftShadowMap;d.append(R.domElement)
 const s=new T.Scene();s.environment=new T.PMREMGenerator(R).fromScene(new RoomEnvironment(),.03).texture;s.environmentIntensity=.55
 const k=new T.DirectionalLight('#fff',2.6);k.position.set(-4,7,6);k.castShadow=true;k.shadow.mapSize.set(2048,2048);k.shadow.radius=6;k.shadow.bias=-.0005;Object.assign(k.shadow.camera,{left:-4,right:4,top:4,bottom:-4});s.add(k)
 build(s);const c=new T.PerspectiveCamera(fov,1,.1,60);c.position.set(...cam);c.lookAt(0,0,0);R.render(s,c)}
// 1 the agent: a head whose face is a prompt
show('none',s=>{
 const small=location.hash==='#small',g=new T.Group(),w=M('#C3D0E8'),o=M('#2A66FF'),am=G('#FFA01A')
 g.add(box(3.1,2.5,2.2,.9,w,[0,-.05,0]),box(2.5,1.68,1,.42,M('#0A0D15',{roughness:.3,clearcoatRoughness:.3,envMapIntensity:.3}),[0,-.08,.72]))
 const p=prompt(small?1.12:1.02,small?.16:.115,am);p.position.set(-.02,-.06,1.24);g.add(p)
 for(const x of[-1,1])g.add(mesh(new RB(.42,1.1,1.1,10,.2),o,[x*1.62,-.05,0]))
 if(!small)g.add(mesh(new T.CylinderGeometry(.08,.08,.5,24),w,[0,1.4,0]),mesh(new T.SphereGeometry(.24,48,48),am,[0,1.74,0]))
 g.rotation.set(.06,0,0);g.position.y=-.42;g.scale.setScalar(1.1);if(small){g.position.y=.05;g.scale.setScalar(1.18)}s.add(g)
 const l=new T.PointLight('#8FB6FF',30);l.position.set(4,-1,2);s.add(l)},[0,.4,10.2])
