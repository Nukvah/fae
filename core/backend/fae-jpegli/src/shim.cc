// JPEG through jpegli, for Fae: one encode (8-bit RGB or grey in, a JPEG file out) and one decode (a JPEG
// file in, 8-bit RGB / grey / CMYK out, with its APP1 and APP2 markers). The Rust side is lib.rs.
// jpegli reports errors through error_exit, as libjpeg does: here a longjmp back to the call, the error
// message kept for Rust.
#include <setjmp.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lib/jpegli/decode.h"
#include "lib/jpegli/encode.h"

extern "C" {

typedef struct {
  unsigned width, height;
  unsigned components;     // 3: RGB, 1: grey
  int quality;             // 1..100: cjpegli's --quality (mapped to a distance); 0: the distance below
  float distance;          // Butteraugli distance (cjpegli's --distance)
  unsigned subsample420;   // 1: 4:2:0 chroma, 0: 4:4:4 (cjpegli's default)
  int progressive_level;   // 0..2 (cjpegli's default: 2)
  unsigned no_adaptive;    // 1: no adaptive quantization (cjpegli's --noadaptive_quantization)
  unsigned std_tables;     // 1: the standard (libjpeg) quantization tables (cjpegli's --std_quant)
} fae_jpegli_params;

typedef struct {
  unsigned width, height;
  unsigned components;  // 3: RGB, 1: grey, 4: CMYK (as stored: Adobe files keep theirs inverted)
  unsigned adobe;       // the file has an Adobe (APP14) marker
  unsigned char* px;
  size_t px_len;
  // the APP1 and APP2 markers in file order: [marker byte][length, u32 little-endian][data] ...
  unsigned char* markers;
  size_t markers_len;
} fae_jpegli_image;

}  // extern "C"

namespace {

struct ErrorMgr {
  jpeg_error_mgr pub;  // first: jpegli sees a jpeg_error_mgr*
  jmp_buf jump;
  char msg[JMSG_LENGTH_MAX];
};

void on_error(j_common_ptr c) {
  ErrorMgr* e = reinterpret_cast<ErrorMgr*>(c->err);
  (*c->err->format_message)(c, e->msg);
  longjmp(e->jump, 1);
}

// warnings (a truncated file, extra bytes ...) are not printed: the image is decoded anyway
void on_output(j_common_ptr) {}

void set_err(char* err, size_t n, const char* what, const char* msg) {
  snprintf(err, n, "jpegli: %s%s%s", what, msg && msg[0] ? ": " : "", msg ? msg : "");
}

}  // namespace

extern "C" {

// Encodes `px` (width x height x components bytes, rows packed); `icc` (may be empty) goes into APP2
// markers. The file in *out (free it with fae_jpegli_free). 0: done; else the error in `err`.
int fae_jpegli_encode(const fae_jpegli_params* p, const unsigned char* px, const unsigned char* icc, size_t icc_len,
                      unsigned char** out, size_t* out_len, char* err, size_t err_len) {
  // everything setjmp returns to lives outside the jumped-over code (volatile where it changes)
  jpeg_compress_struct ci;
  ErrorMgr e;
  unsigned char* volatile buf = nullptr;
  unsigned long volatile size = 0;
  memset(&ci, 0, sizeof(ci));
  e.msg[0] = 0;
  ci.err = jpegli_std_error(&e.pub);
  e.pub.error_exit = on_error;
  e.pub.output_message = on_output;
  *out = nullptr;
  *out_len = 0;
  if (setjmp(e.jump)) {
    set_err(err, err_len, "encoding failed", e.msg);
    jpegli_destroy_compress(&ci);
    if (buf) free(buf);
    return 1;
  }
  jpegli_create_compress(&ci);
  jpegli_mem_dest(&ci, const_cast<unsigned char**>(&buf), const_cast<unsigned long*>(&size));
  ci.image_width = p->width;
  ci.image_height = p->height;
  ci.input_components = p->components == 1 ? 1 : 3;
  ci.in_color_space = p->components == 1 ? JCS_GRAYSCALE : JCS_RGB;
  if (p->std_tables) jpegli_use_standard_quant_tables(&ci);
  jpegli_set_defaults(&ci);
  // as cjpegli (lib/extras/enc/jpegli.cc): 4:4:4 unless asked, AQ, distance, progressive level, optimized
  // Huffman codes; 8-bit input
  ci.comp_info[0].h_samp_factor = p->subsample420 ? 2 : 1;
  ci.comp_info[0].v_samp_factor = p->subsample420 ? 2 : 1;
  for (int i = 1; i < ci.num_components; ++i) {
    ci.comp_info[i].h_samp_factor = 1;
    ci.comp_info[i].v_samp_factor = 1;
  }
  jpegli_enable_adaptive_quantization(&ci, p->no_adaptive ? FALSE : TRUE);
  float d = p->quality > 0 ? jpegli_quality_to_distance(p->quality) : p->distance;
  jpegli_set_distance(&ci, d, TRUE);
  jpegli_set_progressive_level(&ci, p->progressive_level);
  ci.optimize_coding = TRUE;
  jpegli_set_input_format(&ci, JPEGLI_TYPE_UINT8, JPEGLI_NATIVE_ENDIAN);
  jpegli_start_compress(&ci, TRUE);
  if (icc && icc_len) jpegli_write_icc_profile(&ci, icc, static_cast<unsigned int>(icc_len));
  const size_t stride = static_cast<size_t>(p->width) * ci.input_components;
  for (unsigned y = 0; y < p->height; ++y) {
    JSAMPROW row = const_cast<JSAMPROW>(px + y * stride);
    jpegli_write_scanlines(&ci, &row, 1);
  }
  jpegli_finish_compress(&ci);
  jpegli_destroy_compress(&ci);
  *out = buf;
  *out_len = size;
  return 0;
}

// Decodes `data`; scale_denom 1, 2, 4 or 8 decodes at that fraction of the size (the IDCT scaled, as
// libjpeg's draft mode). The result's buffers: free them with fae_jpegli_free. 0: done; else the error.
int fae_jpegli_decode(const unsigned char* data, size_t len, unsigned scale_denom, fae_jpegli_image* img, char* err,
                      size_t err_len) {
  jpeg_decompress_struct di;
  ErrorMgr e;
  memset(&di, 0, sizeof(di));
  memset(img, 0, sizeof(*img));
  e.msg[0] = 0;
  di.err = jpegli_std_error(&e.pub);
  e.pub.error_exit = on_error;
  e.pub.output_message = on_output;
  if (setjmp(e.jump)) {
    set_err(err, err_len, "decoding failed", e.msg);
    jpegli_destroy_decompress(&di);
    free(img->px);
    free(img->markers);
    memset(img, 0, sizeof(*img));
    return 1;
  }
  jpegli_create_decompress(&di);
  jpegli_mem_src(&di, data, static_cast<unsigned long>(len));
  jpegli_save_markers(&di, JPEG_APP0 + 1, 0xFFFF);
  jpegli_save_markers(&di, JPEG_APP0 + 2, 0xFFFF);
  jpegli_read_header(&di, TRUE);
  img->adobe = di.saw_Adobe_marker ? 1 : 0;
  // the markers, oldest first (jpegli keeps them newest first)
  size_t n = 0, total = 0;
  for (jpeg_saved_marker_ptr m = di.marker_list; m; m = m->next) {
    ++n;
    total += 5 + m->data_length;
  }
  if (n) {
    img->markers = static_cast<unsigned char*>(malloc(total));
    if (!img->markers) {
      set_err(err, err_len, "out of memory", nullptr);
      jpegli_destroy_decompress(&di);
      return 1;
    }
    size_t at = total;
    for (jpeg_saved_marker_ptr m = di.marker_list; m; m = m->next) {
      at -= 5 + m->data_length;
      unsigned char* d = img->markers + at;
      uint32_t l = m->data_length;
      d[0] = m->marker;
      d[1] = l & 0xFF;
      d[2] = (l >> 8) & 0xFF;
      d[3] = (l >> 16) & 0xFF;
      d[4] = (l >> 24) & 0xFF;
      memcpy(d + 5, m->data, m->data_length);
    }
    img->markers_len = total;
  }
  // CMYK / YCCK files come out as CMYK (jpegli's default for them), the rest as RGB or grey
  if (di.jpeg_color_space != JCS_CMYK && di.jpeg_color_space != JCS_YCCK) {
    di.out_color_space = di.num_components == 1 ? JCS_GRAYSCALE : JCS_RGB;
  }
  if (scale_denom > 1) {
    di.scale_num = 1;
    di.scale_denom = scale_denom;
  }
  jpegli_start_decompress(&di);
  const size_t stride = static_cast<size_t>(di.output_width) * di.output_components;
  img->width = di.output_width;
  img->height = di.output_height;
  img->components = di.output_components;
  img->px_len = stride * di.output_height;
  img->px = static_cast<unsigned char*>(malloc(img->px_len ? img->px_len : 1));
  if (!img->px) {
    set_err(err, err_len, "out of memory", nullptr);
    jpegli_destroy_decompress(&di);
    free(img->markers);
    memset(img, 0, sizeof(*img));
    return 1;
  }
  while (di.output_scanline < di.output_height) {
    JSAMPROW row = img->px + static_cast<size_t>(di.output_scanline) * stride;
    jpegli_read_scanlines(&di, &row, 1);
  }
  jpegli_finish_decompress(&di);
  jpegli_destroy_decompress(&di);
  return 0;
}

void fae_jpegli_free(void* p) { free(p); }

}  // extern "C"
