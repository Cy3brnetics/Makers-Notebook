/* A stand-in for lvgl.h with the declarations the generator uses, for a
   C syntax check only: it does not prove the real LVGL API matches. */
#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <math.h>
typedef struct lv_obj_t lv_obj_t;
typedef struct lv_event_t lv_event_t;
typedef struct lv_timer_t lv_timer_t;
typedef struct lv_chart_series_t lv_chart_series_t;
typedef struct { uint8_t r, g, b; } lv_color_t;
typedef struct { int unused; } lv_font_t;
typedef int32_t lv_coord_t;
enum { LV_OPA_TRANSP = 0, LV_OPA_50 = 127, LV_OPA_COVER = 255 };
enum { LV_FLEX_FLOW_ROW, LV_FLEX_FLOW_COLUMN, LV_FLEX_FLOW_ROW_WRAP };
enum { LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_END, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_SPACE_BETWEEN };
enum { LV_STATE_CHECKED = 1, LV_STATE_DISABLED = 2 };
enum { LV_OBJ_FLAG_HIDDEN = 1, LV_OBJ_FLAG_CLICKABLE = 2, LV_OBJ_FLAG_SCROLLABLE = 4, LV_OBJ_FLAG_CLICK_FOCUSABLE = 8 };
enum { LV_EVENT_CLICKED, LV_EVENT_VALUE_CHANGED };
enum { LV_ANIM_OFF, LV_ANIM_ON };
enum { LV_PART_KNOB = 0x30000 };
enum { LV_CHART_TYPE_LINE, LV_CHART_AXIS_PRIMARY_Y };
enum { LV_LABEL_LONG_WRAP };
#define LV_SIZE_CONTENT 0x7FFF
#define LV_SYMBOL_POWER "P"
#define LV_SYMBOL_WIFI "W"
#define LV_SYMBOL_CHARGE "C"
#define LV_SYMBOL_REFRESH "R"
#define LV_SYMBOL_WARNING "!"
#define LV_SYMBOL_OK "K"
#define LV_SYMBOL_CLOSE "X"
#define LV_SYMBOL_PLAY ">"
#define LV_SYMBOL_STOP "S"
#define LV_SYMBOL_UP "U"
#define LV_SYMBOL_DOWN "D"
#define LV_SYMBOL_LEFT "L"
#define LV_SYMBOL_RIGHT "R"
#define LV_SYMBOL_HOME "H"
#define LV_SYMBOL_PLUS "+"
#define LV_SYMBOL_MINUS "-"
#define LV_SYMBOL_BATTERY_FULL "B"
#define LV_SYMBOL_BELL "b"
#define LV_FONT_MONTSERRAT_20 1
#define LV_FONT_MONTSERRAT_28 1
extern const lv_font_t lv_font_montserrat_20, lv_font_montserrat_28;
typedef void (*lv_event_cb_t)(lv_event_t *);
typedef void (*lv_timer_cb_t)(lv_timer_t *);
lv_obj_t *lv_obj_create(lv_obj_t *parent);
lv_obj_t *lv_screen_active(void);
void lv_screen_load(lv_obj_t *scr);
lv_obj_t *lv_layer_top(void);
int32_t lv_pct(int32_t v);
lv_color_t lv_color_hex(uint32_t c);
uint32_t lv_tick_get(void);
void lv_obj_set_size(lv_obj_t *o, int32_t w, int32_t h);
void lv_obj_set_width(lv_obj_t *o, int32_t w);
void lv_obj_center(lv_obj_t *o);
void lv_obj_set_flex_flow(lv_obj_t *o, int flow);
void lv_obj_set_flex_align(lv_obj_t *o, int main, int cross, int track);
void lv_obj_set_flex_grow(lv_obj_t *o, uint8_t g);
void lv_obj_set_style_pad_all(lv_obj_t *o, int32_t v, uint32_t sel);
void lv_obj_set_style_pad_row(lv_obj_t *o, int32_t v, uint32_t sel);
void lv_obj_set_style_pad_column(lv_obj_t *o, int32_t v, uint32_t sel);
void lv_obj_set_style_bg_color(lv_obj_t *o, lv_color_t c, uint32_t sel);
void lv_obj_set_style_bg_opa(lv_obj_t *o, uint8_t v, uint32_t sel);
void lv_obj_set_style_text_color(lv_obj_t *o, lv_color_t c, uint32_t sel);
void lv_obj_set_style_text_font(lv_obj_t *o, const lv_font_t *f, uint32_t sel);
void lv_obj_set_style_border_width(lv_obj_t *o, int32_t v, uint32_t sel);
void lv_obj_set_style_border_color(lv_obj_t *o, lv_color_t c, uint32_t sel);
void lv_obj_remove_style(lv_obj_t *o, void *style, uint32_t sel);
void lv_obj_add_flag(lv_obj_t *o, int f);
void lv_obj_remove_flag(lv_obj_t *o, int f);
void lv_obj_add_state(lv_obj_t *o, int s);
void lv_obj_remove_state(lv_obj_t *o, int s);
bool lv_obj_has_state(const lv_obj_t *o, int s);
void lv_obj_add_event_cb(lv_obj_t *o, lv_event_cb_t cb, int filter, void *user);
lv_obj_t *lv_label_create(lv_obj_t *p);
void lv_label_set_text(lv_obj_t *o, const char *t);
void lv_label_set_text_fmt(lv_obj_t *o, const char *fmt, ...);
void lv_label_set_long_mode(lv_obj_t *o, int m);
lv_obj_t *lv_button_create(lv_obj_t *p);
lv_obj_t *lv_switch_create(lv_obj_t *p);
lv_obj_t *lv_checkbox_create(lv_obj_t *p);
void lv_checkbox_set_text(lv_obj_t *o, const char *t);
lv_obj_t *lv_slider_create(lv_obj_t *p);
void lv_slider_set_range(lv_obj_t *o, int32_t a, int32_t b);
void lv_slider_set_value(lv_obj_t *o, int32_t v, int anim);
int32_t lv_slider_get_value(const lv_obj_t *o);
lv_obj_t *lv_spinbox_create(lv_obj_t *p);
void lv_spinbox_set_digit_format(lv_obj_t *o, uint32_t digits, uint32_t sep);
void lv_spinbox_set_range(lv_obj_t *o, int32_t a, int32_t b);
void lv_spinbox_set_step(lv_obj_t *o, uint32_t s);
void lv_spinbox_set_value(lv_obj_t *o, int32_t v);
int32_t lv_spinbox_get_value(lv_obj_t *o);
lv_obj_t *lv_textarea_create(lv_obj_t *p);
void lv_textarea_set_one_line(lv_obj_t *o, bool en);
void lv_textarea_set_placeholder_text(lv_obj_t *o, const char *t);
void lv_textarea_set_text(lv_obj_t *o, const char *t);
const char *lv_textarea_get_text(const lv_obj_t *o);
void lv_textarea_set_password_mode(lv_obj_t *o, bool en);
void lv_textarea_add_text(lv_obj_t *o, const char *t);
void lv_textarea_add_char(lv_obj_t *o, uint32_t c);
void lv_textarea_set_cursor_click_pos(lv_obj_t *o, bool en);
void lv_textarea_set_max_length(lv_obj_t *o, uint32_t n);
lv_obj_t *lv_dropdown_create(lv_obj_t *p);
void lv_dropdown_set_options(lv_obj_t *o, const char *opts);
void lv_dropdown_set_selected(lv_obj_t *o, uint32_t i);
int32_t lv_dropdown_get_option_index(lv_obj_t *o, const char *opt);
void lv_dropdown_get_selected_str(const lv_obj_t *o, char *buf, uint32_t size);
lv_obj_t *lv_arc_create(lv_obj_t *p);
void lv_arc_set_bg_angles(lv_obj_t *o, int32_t a, int32_t b);
void lv_arc_set_range(lv_obj_t *o, int32_t a, int32_t b);
void lv_arc_set_value(lv_obj_t *o, int32_t v);
lv_obj_t *lv_bar_create(lv_obj_t *p);
void lv_bar_set_range(lv_obj_t *o, int32_t a, int32_t b);
void lv_bar_set_value(lv_obj_t *o, int32_t v, int anim);
lv_obj_t *lv_led_create(lv_obj_t *p);
void lv_led_set_color(lv_obj_t *o, lv_color_t c);
void lv_led_on(lv_obj_t *o);
void lv_led_off(lv_obj_t *o);
lv_obj_t *lv_chart_create(lv_obj_t *p);
void lv_chart_set_type(lv_obj_t *o, int t);
void lv_chart_set_point_count(lv_obj_t *o, uint32_t n);
void lv_chart_set_range(lv_obj_t *o, int axis, int32_t a, int32_t b);
lv_chart_series_t *lv_chart_add_series(lv_obj_t *o, lv_color_t c, int axis);
void lv_chart_set_next_value(lv_obj_t *o, lv_chart_series_t *s, int32_t v);
lv_obj_t *lv_table_create(lv_obj_t *p);
void lv_table_set_cell_value(lv_obj_t *o, uint32_t row, uint32_t col, const char *t);
void lv_table_set_column_count(lv_obj_t *o, uint32_t n);
void lv_table_set_row_count(lv_obj_t *o, uint32_t n);
lv_obj_t *lv_tabview_create(lv_obj_t *p);
lv_obj_t *lv_tabview_add_tab(lv_obj_t *tv, const char *name);
lv_timer_t *lv_timer_create(lv_timer_cb_t cb, uint32_t period, void *user);
