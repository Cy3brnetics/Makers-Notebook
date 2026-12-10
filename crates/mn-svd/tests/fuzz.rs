//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


const SVD: &str = r#"<?xml version="1.0"?>
<device><name>TEST</name><width>32</width><size>32</size><resetValue>0</resetValue>
<peripherals>
 <peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress>
  <registers>
   <register><name>MODER</name><addressOffset>0x00</addressOffset><size>32</size><resetValue>0xA8000000</resetValue>
    <fields><field><name>MODER0</name><bitOffset>0</bitOffset><bitWidth>2</bitWidth>
      <enumeratedValues><enumeratedValue><name>Input</name><value>0</value></enumeratedValue></enumeratedValues></field>
     <field><name>MODER15</name><bitRange>[31:30]</bitRange></field></fields></register>
   <cluster><name>CH[%s]</name><dim>4</dim><dimIncrement>0x10</dimIncrement><addressOffset>0x100</addressOffset>
    <register><name>CR</name><addressOffset>0</addressOffset></register></cluster>
  </registers></peripheral>
 <peripheral derivedFrom="GPIOA"><name>GPIOB</name><baseAddress>0x40020400</baseAddress></peripheral>
</peripherals></device>"#;

#[test]
fn fuzz_svd() {
    Fuzz::new("svd").seed(SVD).dict(["<dim>", "</dim>", "<dim>4294967295</dim>", "<bitWidth>64</bitWidth>", "<bitOffset>63</bitOffset>", "[%s]", "%s", "derivedFrom=\"GPIOB\"", "0xFFFFFFFFFFFFFFFF", "<dimIncrement>0</dimIncrement>", "<bitRange>[0:31]</bitRange>", "<"]).run_str(|t| {
        if let Ok(d) = mn_svd::parse(t) {
            for r in d.peripherals.iter().flat_map(|p| &p.registers).take(200) {
                let _ = mn_svd::decode(r, 0xdead_beef_cafe_f00d);
            }
        }
    });
}

#[test]
fn derived_from_cycle_terminates() {
    let x = SVD.replace("<peripheral><name>GPIOA</name>", "<peripheral derivedFrom=\"GPIOB\"><name>GPIOA</name>");
    let _ = mn_svd::parse(&x);
    let dim = SVD.replace("<dim>4</dim>", "<dim>4294967295</dim>");
    let _ = mn_svd::parse(&dim);
}
