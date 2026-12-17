import fragment from './tide.frag?raw'

type Source = HTMLImageElement | HTMLVideoElement
type Frame = [number, number, number, number, number]
type Paint = (source: Source, frame: Frame) => void

// The loop omits the bottom of the 16:9 master. Keep the poster and horizon in master coordinates.
function heightFraction(source: Source) {
  return source instanceof HTMLVideoElement ? (source.videoHeight * 16) / (source.videoWidth * 9) : 1
}

const vertex = `attribute vec2 a;
varying vec2 uv;
void main() {
  gl_Position = vec4(a, 0., 1.);
  uv = vec2(a.x, -a.y) * .5 + .5;
}`

function webgl(gl: WebGLRenderingContext): Paint {
  const program = gl.createProgram()!
  function attach(type: number, code: string) {
    const shader = gl.createShader(type)!
    gl.shaderSource(shader, code)
    gl.compileShader(shader)
    gl.attachShader(program, shader)
    gl.deleteShader(shader)
  }
  attach(gl.VERTEX_SHADER, vertex)
  attach(gl.FRAGMENT_SHADER, fragment)
  gl.linkProgram(program)
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program) ?? '')
  gl.useProgram(program)
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW)
  const position = gl.getAttribLocation(program, 'a')
  gl.enableVertexAttribArray(position)
  gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0)
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture())
  for (const axis of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T])
    gl.texParameteri(gl.TEXTURE_2D, axis, gl.CLAMP_TO_EDGE)
  for (const filter of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER])
    gl.texParameteri(gl.TEXTURE_2D, filter, gl.LINEAR)
  gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE)
  const size = gl.getUniformLocation(program, 'size')
  const crop = gl.getUniformLocation(program, 'crop')
  const pitch = gl.getUniformLocation(program, 'pitch')
  const fraction = gl.getUniformLocation(program, 'heightFraction')
  return (source, [x, y, w, h, dot]) => {
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source)
    gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight)
    gl.uniform2f(size, gl.drawingBufferWidth, gl.drawingBufferHeight)
    gl.uniform4f(crop, x, y, w, h)
    gl.uniform1f(pitch, dot)
    gl.uniform1f(fraction, heightFraction(source))
    gl.drawArrays(gl.TRIANGLES, 0, 3)
  }
}

function smooth(value: number) {
  const t = Math.max(0, Math.min(1, value))
  return t * t * (3 - 2 * t)
}

// Cache one repeating print cell, indexed by dot position and source luminance.
function inks(pitch: number) {
  const palette = [
    [27, 26, 29],
    [48, 46, 50],
    [111, 93, 99],
    [255, 188, 150],
    [232, 229, 233],
  ]
  const levels = [17, 78, 139, 184, 205]
  const table = new Uint32Array(pitch * pitch * 256)
  for (let cell = 0; cell < pitch * pitch; cell++) {
    const a = (2 * Math.PI) / pitch
    const tone = 0.5 - 0.5 * Math.cos((cell % pitch) * a) * Math.cos(Math.floor(cell / pitch) * a)
    const spot = 0.32 * tone + 0.68 * smooth(tone)
    for (let l = 0; l < 256; l++) {
      const z = l < 78 ? 0 : l < 139 ? 1 : l < 184 ? 2 : 3
      const t = (l - levels[z]) / (levels[z + 1] - levels[z])
      const mix = t <= 0 ? 0 : t >= 1 ? 1 : smooth(0.5 + (0.5 + (t - 0.5) / 0.9 - spot) * 0.67 * pitch)
      const [r, g, b] = palette[z].map((c, i) => Math.round(c + (palette[z + 1][i] - c) * mix))
      table[cell * 256 + l] = r | (g << 8) | (b << 16) | 0xff000000
    }
  }
  return table
}

function paper(ctx: CanvasRenderingContext2D): Paint {
  let table: Uint32Array | undefined
  return (source, [x, y, sw, sh, dot]) => {
    const { width, height } = ctx.canvas
    const pitch = Math.max(4, Math.min(11, Math.round(dot)))
    if (table?.length !== pitch * pitch * 256) table = inks(pitch)
    ctx.clearRect(0, 0, width, height)
    ctx.drawImage(source, x * width, y * height, sw * width, sh * height * heightFraction(source))
    const image = ctx.getImageData(0, 0, width, height)
    const pixels = new Uint32Array(image.data.buffer)
    for (let j = Math.max(0, Math.floor(y * height)); j < height; j++) {
      const v = (j / height - y) / sh
      const limit = 123 + 26 * (1 - smooth((v - 0.01) / 0.16))
      const base = (j % pitch) * pitch
      for (let i = 0, offset = j * width; i < width; i++, offset++) {
        const l = image.data[offset * 4]
        const ink = table[(base + (i % pitch)) * 256 + l]
        pixels[offset] = v < 0.188 ? (ink & 0xffffff) | ((255 * smooth((l - limit) / 39)) << 24) : ink
      }
    }
    ctx.putImageData(image, 0, 0)
    const shade = ctx.createLinearGradient(0, 0.795 * height, 0, 0.928 * height)
    shade.addColorStop(0, '#1b1a1d00')
    shade.addColorStop(0.52, '#1b1a1d96')
    shade.addColorStop(1, '#1b1a1df5')
    ctx.fillStyle = shade
    ctx.fillRect(0, 0.795 * height, width, height)
  }
}

export function ocean(canvas: HTMLCanvasElement, movie: HTMLVideoElement, poster: HTMLImageElement) {
  const controller = new AbortController()
  const { signal } = controller
  const gl = canvas.getContext('webgl', {
    antialias: false,
    depth: false,
    premultipliedAlpha: false,
    preserveDrawingBuffer: true,
    powerPreference: 'low-power',
  })
  let paint: Paint | undefined
  let frame: Frame
  function draw() {
    const source = movie.readyState >= 2 && !movie.error ? movie : poster
    if (!paint || !frame || (source === poster && !poster.naturalWidth)) return
    try {
      paint(source, frame)
    } catch {
      paint = undefined
      canvas.hidden = true
    }
  }
  function setup() {
    try {
      paint = gl ? webgl(gl) : paper(canvas.getContext('2d', { willReadFrequently: true })!)
      canvas.hidden = false
      draw()
    } catch {
      canvas.hidden = true
    }
  }
  function resize() {
    const { clientWidth: width, clientHeight: height } = canvas.parentElement!
    if (!width || !height) return
    const scale = gl
      ? Math.min(2, devicePixelRatio, Math.sqrt(2359296 / (width * height)))
      : Math.min(1, 1000 / width, 878 / height)
    canvas.width = Math.round(width * scale)
    canvas.height = Math.round(height * scale)
    const ratio = width / height
    const h = Math.max(0.78, ratio * 0.48)
    const w = Math.max(1, (0.77 * 1.72) / ratio)
    const x = Math.min(0, Math.max(1 - w, 0.46 - 0.35 * w))
    const y = (ratio <= 1.1 ? 0.541 : 0.52) - 0.188 * h
    frame = [x, y, w, h, Math.max(5, Math.min(width * 0.0072, 14)) * scale]
    draw()
  }
  setup()
  const observer = new ResizeObserver(resize)
  observer.observe(canvas.parentElement!)
  canvas.addEventListener(
    'webglcontextlost',
    (event) => {
      event.preventDefault()
      paint = undefined
      canvas.hidden = true
    },
    { signal },
  )
  canvas.addEventListener('webglcontextrestored', setup, { signal })
  poster.addEventListener('load', draw, { signal })
  for (const event of ['loadeddata', 'pause', 'seeked', 'error'])
    movie.addEventListener(event, draw, { signal })
  let id = 0
  const videoFrames = typeof movie.requestVideoFrameCallback === 'function'
  function tick() {
    draw()
    if (!movie.paused) id = videoFrames ? movie.requestVideoFrameCallback(tick) : requestAnimationFrame(tick)
  }
  function stop() {
    if (videoFrames) movie.cancelVideoFrameCallback(id)
    else cancelAnimationFrame(id)
  }
  movie.addEventListener(
    'playing',
    () => {
      stop()
      tick()
    },
    { signal },
  )
  return () => {
    controller.abort()
    observer.disconnect()
    stop()
  }
}
