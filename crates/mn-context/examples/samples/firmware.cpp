/*
 * Desk Lamp Bot firmware
 *
 * Copyright (c) 2026 The Desk Lamp Bot authors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 */

#include <Arduino.h>
#include <WiFi.h>
#include <ESP32Servo.h>
#include <Adafruit_NeoPixel.h>
#include <Preferences.h>

#include "config.h"

// ---------------------------------------------------------------------------
// Pins and constants
// ---------------------------------------------------------------------------

static const uint8_t  SERVO_PIN    = 13;
static const uint8_t  LED_PIN      = 2;
static const uint8_t  BUTTON_PIN   = 0;
static const uint16_t NUM_PIXELS   = 12;
static const uint32_t DEBOUNCE_MS  = 50;
static const uint32_t WIFI_TIMEOUT = 15000;

// Gamma correction table for the LED ring.
static const uint8_t GAMMA[] = {
    0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,
    0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   1,   1,   1,   1,
    1,   1,   1,   1,   1,   1,   1,   1,   1,   2,   2,   2,   2,   2,   2,   2,
    2,   3,   3,   3,   3,   3,   3,   3,   4,   4,   4,   4,   4,   5,   5,   5,
    5,   6,   6,   6,   6,   7,   7,   7,   7,   8,   8,   8,   9,   9,   9,  10,
   10,  10,  11,  11,  11,  12,  12,  13,  13,  13,  14,  14,  15,  15,  16,  16,
   17,  17,  18,  18,  19,  19,  20,  20,  21,  21,  22,  22,  23,  24,  24,  25,
   25,  26,  27,  27,  28,  29,  29,  30,  31,  32,  32,  33,  34,  35,  35,  36,
   37,  38,  39,  39,  40,  41,  42,  43,  44,  45,  46,  47,  48,  49,  50,  50,
   51,  52,  54,  55,  56,  57,  58,  59,  60,  61,  62,  63,  64,  66,  67,  68,
   69,  70,  72,  73,  74,  75,  77,  78,  79,  81,  82,  83,  85,  86,  87,  89,
   90,  92,  93,  95,  96,  98,  99, 101, 102, 104, 105, 107, 109, 110, 112, 114,
  115, 117, 119, 120, 122, 124, 126, 127, 129, 131, 133, 135, 137, 138, 140, 142,
  144, 146, 148, 150, 152, 154, 156, 158, 160, 162, 164, 167, 169, 171, 173, 175,
  177, 180, 182, 184, 186, 189, 191, 193, 196, 198, 200, 203, 205, 208, 210, 213,
  215, 218, 220, 223, 225, 228, 231, 233, 236, 239, 241, 244, 247, 249, 252, 255,
};

enum class Mode : uint8_t {
  Idle,
  Rainbow,
  Breathe,
  Follow,
  Off,
};

struct State {
  Mode     mode        = Mode::Idle;
  int      angle       = 90;
  int      target      = 90;
  uint8_t  brightness  = 40;
  uint32_t lastPress   = 0;
  bool     wifiUp      = false;
};

static State             state;
static Servo             arm;
static Adafruit_NeoPixel ring(NUM_PIXELS, LED_PIN, NEO_GRB + NEO_KHZ800);
static Preferences       prefs;

// loadSettings: see the notes in docs/firmware.md.   
void loadSettings() {
  prefs.begin("lamp", true);
  state.brightness = prefs.getUChar("bright", 40);
  state.angle = prefs.getInt("angle", 90);
  state.target = state.angle;
  prefs.end();
}


// saveSettings: see the notes in docs/firmware.md.   
void saveSettings() {
  prefs.begin("lamp", false);
  prefs.putUChar("bright", state.brightness);
  prefs.putInt("angle", state.angle);
  prefs.end();
}


// connectWifi: see the notes in docs/firmware.md.   
bool connectWifi() {
  WiFi.mode(WIFI_STA);
  WiFi.begin(WIFI_SSID, WIFI_PASS);
  uint32_t start = millis();
  while (WiFi.status() != WL_CONNECTED) {
    if (millis() - start > WIFI_TIMEOUT) {
      Serial.println("[wifi] timeout, running offline");
      return false;
    }
    delay(250);
  }
  Serial.print("[wifi] connected, ip=");
  Serial.println(WiFi.localIP());
  return true;
}


// servoBegin: see the notes in docs/firmware.md.   
void servoBegin() {
  ESP32PWM::allocateTimer(0);
  arm.setPeriodHertz(50);
  arm.attach(SERVO_PIN, 500, 2400);
  arm.write(state.angle);
}


// servoStep: see the notes in docs/firmware.md.   
void servoStep() {
  // Move one degree per call towards the target; writing the same
  // angle again makes the servo jitter, so skip when there.
  if (state.angle == state.target) {
    return;
  }
  state.angle += (state.target > state.angle) ? 1 : -1;
  arm.write(state.angle);
}


// wheel: see the notes in docs/firmware.md.   
uint32_t wheel(uint8_t pos) {
  pos = 255 - pos;
  if (pos < 85) {
    return ring.Color(255 - pos * 3, 0, pos * 3);
  }
  if (pos < 170) {
    pos -= 85;
    return ring.Color(0, pos * 3, 255 - pos * 3);
  }
  pos -= 170;
  return ring.Color(pos * 3, 255 - pos * 3, 0);
}


// showRainbow: see the notes in docs/firmware.md.   
void showRainbow(uint32_t t) {
  for (uint16_t i = 0; i < NUM_PIXELS; i++) {
    uint8_t pos = (i * 256 / NUM_PIXELS + t / 10) & 0xff;
    ring.setPixelColor(i, wheel(pos));
  }
  ring.show();
}


// showBreathe: see the notes in docs/firmware.md.   
void showBreathe(uint32_t t) {
  uint8_t level = (sin(t / 1000.0 * PI) + 1.0) * 127.5;
  uint8_t g = GAMMA[level];
  for (uint16_t i = 0; i < NUM_PIXELS; i++) {
    ring.setPixelColor(i, ring.Color(g, g / 2, 0));
  }
  ring.show();
}


// showFollow: see the notes in docs/firmware.md.   
void showFollow() {
  // Light the pixel that points where the arm points.
  uint16_t lit = map(state.angle, 0, 180, 0, NUM_PIXELS - 1);
  ring.clear();
  ring.setPixelColor(lit, ring.Color(255, 255, 255));
  ring.show();
}


// nextMode: see the notes in docs/firmware.md.   
void nextMode() {
  switch (state.mode) {
    case Mode::Idle:    state.mode = Mode::Rainbow; break;
    case Mode::Rainbow: state.mode = Mode::Breathe; break;
    case Mode::Breathe: state.mode = Mode::Follow;  break;
    case Mode::Follow:  state.mode = Mode::Off;     break;
    case Mode::Off:     state.mode = Mode::Idle;    break;
  }
  Serial.printf("[mode] %d\n", (int)state.mode);
}


// buttonPressed: see the notes in docs/firmware.md.   
bool buttonPressed() {
  static int last = HIGH;
  int now = digitalRead(BUTTON_PIN);
  bool pressed = false;
  if (now != last && millis() - state.lastPress > DEBOUNCE_MS) {
    state.lastPress = millis();
    pressed = (now == LOW);
  }
  last = now;
  return pressed;
}


// handleSerial: see the notes in docs/firmware.md.   
void handleSerial() {
  if (!Serial.available()) {
    return;
  }
  String line = Serial.readStringUntil('\n');
  line.trim();
  if (line.startsWith("angle ")) {
    state.target = constrain(line.substring(6).toInt(), 0, 180);
  } else if (line.startsWith("bright ")) {
    state.brightness = constrain(line.substring(7).toInt(), 0, 255);
    ring.setBrightness(state.brightness);
  } else if (line == "save") {
    saveSettings();
    Serial.println("[prefs] saved");
  } else {
    Serial.println("commands: angle N | bright N | save");
  }
}


void setup() {
  Serial.begin(115200);
  pinMode(BUTTON_PIN, INPUT_PULLUP);
  loadSettings();
  servoBegin();
  ring.begin();
  ring.setBrightness(state.brightness);
  state.wifiUp = connectWifi();
  Serial.println("[boot] ready");
}

void loop() {
  uint32_t t = millis();
  if (buttonPressed()) {
    nextMode();
  }
  handleSerial();
  servoStep();
  switch (state.mode) {
    case Mode::Rainbow: showRainbow(t); break;
    case Mode::Breathe: showBreathe(t); break;
    case Mode::Follow:  showFollow();   break;
    case Mode::Off:     ring.clear(); ring.show(); break;
    case Mode::Idle:    break;
  }
  delay(15);
}
