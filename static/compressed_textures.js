// Lets a GLTFLoader read avatars whose textures are GPU-compressed (KTX2): Lumi's outfits arrive that way, and the presets
// ship that way. They take a quarter of the video memory of the same textures as PNG. Ordinary .vrm files load as before.
// The same file as Lumi's server/static/compressed_textures.js, less what asks her server for them.

import * as THREE from 'three';
import { KTX2Loader } from 'three/addons/loaders/KTX2Loader.js';

// One loader for the page: each has its own worker pool.
const ktx2 = new KTX2Loader().setTranscoderPath(new URL('./vendor/three/examples/jsm/libs/basis/', import.meta.url).href);

// Call once with the page's renderer, before the first avatar loads: which compressed formats does this GPU take?
// A PC's driver may also offer the phone formats (ASTC, ETC2) its card can't read, unpacking them in video memory as if they
// were PNGs: where there is BC7, only BC7.
export function detectCompressedTextures(renderer) {
  ktx2.detectSupport(renderer);
  const formats = ktx2.workerConfig;
  if (formats.bptcSupported) formats.astcSupported = formats.etc1Supported = formats.etc2Supported = false;
}

export function readCompressedTextures(gltfLoader) { return gltfLoader.setKTX2Loader(ktx2); }

// A size x size RGBA copy of a texture (sRGB bytes), for code that needs its colours. A compressed texture has no image
// a 2D canvas could draw, so the GPU draws it.
export function texturePixels(renderer, texture, size) {
  if (!texture.isCompressedTexture) {
    const c = document.createElement('canvas'); c.width = c.height = size;
    const g = c.getContext('2d', { willReadFrequently: true }); g.drawImage(texture.image, 0, 0, size, size);
    return g.getImageData(0, 0, size, size).data;
  }
  const target = new THREE.WebGLRenderTarget(size, size, { depthBuffer: false });
  const material = new THREE.ShaderMaterial({
    uniforms: { map: { value: texture } }, depthTest: false, depthWrite: false, blending: THREE.NoBlending,
    vertexShader: 'varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(position.xy, 0.0, 1.0); }',
    fragmentShader: `uniform sampler2D map; varying vec2 vUv;
      void main(){ vec4 t = texture2D(map, vUv);
        gl_FragColor = vec4(mix(t.rgb * 12.92, 1.055 * pow(t.rgb, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, t.rgb)), t.a); }`,
  });
  const quad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), material); quad.frustumCulled = false;
  const scene = new THREE.Scene(); scene.add(quad);
  const before = renderer.getRenderTarget(), pixels = new Uint8Array(size * size * 4);
  try {
    renderer.setRenderTarget(target);
    renderer.render(scene, new THREE.Camera());
    renderer.readRenderTargetPixels(target, 0, 0, size, size, pixels);
  } finally {
    renderer.setRenderTarget(before);
    target.dispose(); material.dispose(); quad.geometry.dispose();
  }
  return pixels;
}
