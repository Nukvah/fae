/* One still picture through libaom's AV1 encoder (all-intra), for Fae's AVIF output. The Rust side (lib.rs)
 * gives planes of 16-bit samples (8- or 10-bit values) and gets the AV1 OBU stream back. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "aom/aom_encoder.h"
#include "aom/aomcx.h"

typedef struct {
  unsigned width, height;
  unsigned depth;     /* 8 or 10 */
  unsigned mono;      /* 1: a single plane (alpha) */
  unsigned i420;      /* 1: 4:2:0, 0: 4:4:4 (colour only) */
  unsigned cq;        /* 0..63 */
  unsigned lossless;  /* 1: lossless (cq ignored) */
  unsigned speed;     /* cpu-used 0..9 */
  unsigned tune;      /* AOM_TUNE_* */
  int sharpness;      /* 0..7, -1: the tune's own */
  unsigned threads;
  unsigned color;     /* 1: tag BT.709 primaries / sRGB transfer / BT.709 matrix */
} fae_aom_params;

typedef struct {
  unsigned char *data;
  size_t len, cap;
} buf;

static int push(buf *b, const void *p, size_t n) {
  if (b->len + n > b->cap) {
    size_t cap = b->cap ? b->cap * 2 : 1 << 16;
    while (cap < b->len + n) cap *= 2;
    unsigned char *d = (unsigned char *)realloc(b->data, cap);
    if (!d) return 0;
    b->data = d;
    b->cap = cap;
  }
  memcpy(b->data + b->len, p, n);
  b->len += n;
  return 1;
}

static void fail(char *err, size_t n, const char *what, aom_codec_ctx_t *ctx) {
  const char *d;
  if (!ctx) {
    snprintf(err, n, "libaom: %s", what);
    return;
  }
  d = aom_codec_error_detail(ctx);
  snprintf(err, n, "libaom: %s: %s%s%s", what, aom_codec_error(ctx), d && d[0] ? " - " : "", d && d[0] ? d : "");
}

static int drain(aom_codec_ctx_t *ctx, buf *out) {
  aom_codec_iter_t it = NULL;
  const aom_codec_cx_pkt_t *pkt;
  while ((pkt = aom_codec_get_cx_data(ctx, &it)) != NULL) {
    if (pkt->kind == AOM_CODEC_CX_FRAME_PKT && !push(out, pkt->data.frame.buf, pkt->data.frame.sz)) return 0;
  }
  return 1;
}

#define CTRL(id, v)                                         \
  if (aom_codec_control(&ctx, id, v) != AOM_CODEC_OK) {     \
    fail(err, err_len, "setting " #id, &ctx);               \
    goto done;                                              \
  }

/* planes: Y (and Cb, Cr unless mono), each a tightly packed array of 16-bit samples. 0 on success, with
 * *out (free with fae_aom_free) and *out_len set; else 1 and a message in err. */
int fae_aom_encode(const fae_aom_params *p, const unsigned short *const planes[3], unsigned char **out, size_t *out_len,
                   char *err, size_t err_len) {
  aom_codec_iface_t *iface = aom_codec_av1_cx();
  aom_codec_enc_cfg_t cfg;
  aom_codec_ctx_t ctx;
  aom_image_t img;
  int ok = 0, inited = 0, have_img = 0;
  buf b = {0};
  const int hbd = p->depth > 8;
  const int sub = p->mono || p->i420;
  aom_img_fmt_t fmt = sub ? AOM_IMG_FMT_I420 : AOM_IMG_FMT_I444;
  if (hbd) fmt = (aom_img_fmt_t)(fmt | AOM_IMG_FMT_HIGHBITDEPTH);

  if (aom_codec_enc_config_default(iface, &cfg, AOM_USAGE_ALL_INTRA) != AOM_CODEC_OK) {
    fail(err, err_len, "no default configuration", NULL);
    return 1;
  }
  cfg.g_w = p->width;
  cfg.g_h = p->height;
  cfg.g_threads = p->threads;
  cfg.g_bit_depth = (aom_bit_depth_t)p->depth;
  cfg.g_input_bit_depth = p->depth;
  cfg.g_profile = (!p->mono && !p->i420) ? 1 : 0; /* 4:4:4 needs the High profile */
  cfg.monochrome = p->mono;
  cfg.g_limit = 1;  /* one frame: a still picture */
  cfg.g_lag_in_frames = 0;
  cfg.rc_end_usage = AOM_Q;
  cfg.rc_min_quantizer = 0;
  cfg.rc_max_quantizer = p->lossless ? 0 : 63;
  if (aom_codec_enc_init(&ctx, iface, &cfg, hbd ? AOM_CODEC_USE_HIGHBITDEPTH : 0) != AOM_CODEC_OK) {
    fail(err, err_len, "init", &ctx);
    return 1;
  }
  inited = 1;
  CTRL(AOME_SET_CPUUSED, (int)p->speed);
  if (p->lossless) {
    CTRL(AV1E_SET_LOSSLESS, 1u);
  } else {
    CTRL(AOME_SET_CQ_LEVEL, p->cq);
  }
  if (!p->lossless) { /* the image tunes' delta-q / chroma delta-q don't go with lossless */
    CTRL(AOME_SET_TUNING, (int)p->tune);
    if (p->sharpness >= 0) CTRL(AOME_SET_SHARPNESS, (unsigned)p->sharpness); /* after the tune: it sets its own */
  }
  CTRL(AV1E_SET_ROW_MT, 1u);
  if (p->threads > 1) CTRL(AV1E_SET_AUTO_TILES, 1u);
  CTRL(AV1E_SET_COLOR_RANGE, (int)AOM_CR_FULL_RANGE);
  if (p->color) {
    CTRL(AV1E_SET_COLOR_PRIMARIES, (int)AOM_CICP_CP_BT_709);
    CTRL(AV1E_SET_TRANSFER_CHARACTERISTICS, (int)AOM_CICP_TC_SRGB);
    CTRL(AV1E_SET_MATRIX_COEFFICIENTS, (int)AOM_CICP_MC_BT_709);
  }

  if (!aom_img_alloc(&img, fmt, p->width, p->height, 16)) {
    fail(err, err_len, "out of memory", NULL);
    goto done;
  }
  have_img = 1;
  img.range = AOM_CR_FULL_RANGE;
  img.bit_depth = p->depth;
  img.monochrome = p->mono;
  for (int pl = 0; pl < 3; pl++) {
    const unsigned pw = pl && sub ? (p->width + 1) >> 1 : p->width;
    const unsigned ph = pl && sub ? (p->height + 1) >> 1 : p->height;
    const unsigned short mid = (unsigned short)(1u << (p->depth - 1));
    for (unsigned y = 0; y < ph; y++) {
      unsigned char *row = img.planes[pl] + (size_t)y * img.stride[pl];
      const unsigned short *s = (p->mono && pl) ? NULL : planes[pl] + (size_t)y * pw;
      if (hbd) {
        unsigned short *d = (unsigned short *)row;
        for (unsigned x = 0; x < pw; x++) d[x] = s ? s[x] : mid;
      } else {
        for (unsigned x = 0; x < pw; x++) row[x] = (unsigned char)(s ? s[x] : mid);
      }
    }
  }
  if (aom_codec_encode(&ctx, &img, 0, 1, 0) != AOM_CODEC_OK) {
    fail(err, err_len, "encode", &ctx);
    goto done;
  }
  if (!drain(&ctx, &b)) goto oom;
  if (aom_codec_encode(&ctx, NULL, 0, 0, 0) != AOM_CODEC_OK) {
    fail(err, err_len, "flush", &ctx);
    goto done;
  }
  if (!drain(&ctx, &b)) goto oom;
  if (!b.len) {
    fail(err, err_len, "no output", NULL);
    goto done;
  }
  ok = 1;
  goto done;
oom:
  fail(err, err_len, "out of memory", NULL);
done:
  if (have_img) aom_img_free(&img);
  if (inited) aom_codec_destroy(&ctx);
  if (!ok) {
    free(b.data);
    return 1;
  }
  *out = b.data;
  *out_len = b.len;
  return 0;
}

void fae_aom_free(unsigned char *p) { free(p); }

const char *fae_aom_version(void) { return aom_codec_version_str(); }
