# Plan: Doorbell

Goal: a battery doorbell that rings on a button press and on motion.

- [x] 1. Wire the button, LED and buzzer on a breadboard @who(human)
- [x] 2. Test the buzzer with a tone sketch @who(ai)
- [ ] 3. Write the debounce function for the button @who(ai)
  - depends on: 2
  - done when: the sketch compiles and one press gives one ring
- [ ] 4. Add deep sleep between rings @who(ai)
  - depends on: 3
  - done when: idle current is under 50 uA
- [ ] 5. Fit the PIR motion sensor @who(human)
  - blocked: waiting for parts (PIR sensor ordered, not delivered)
- [ ] 6. Design the enclosure lid @who(both)
  - depends on: 1
  - done when: the lid prints and closes
