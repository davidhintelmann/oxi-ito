# Third-party notices

- **QuantLib v1.44.1** (<https://github.com/lballabio/QuantLib>). Files ported
  from it name the original path and copyright holders in their header. Its
  license is reproduced in full in `LICENSE`.

- **libm** (<https://github.com/rust-lang/compiler-builtins>), a dependency under
  the MIT license, supplies the error function. It is translated from musl, whose
  version comes from FreeBSD and carries this notice: "Copyright (C) 1993 by Sun
  Microsystems, Inc. All rights reserved. Developed at SunPro, a Sun
  Microsystems, Inc. business. Permission to use, copy, modify, and distribute
  this software is freely granted, provided that this notice is preserved."

No code from Numerical Recipes, MINPACK, Peter Jäckel, Matsumoto and Nishimura,
or Joe and Kuo is included, and none of QuantLib's own copy of Sun's functions. QuantLib's own license
mentions some of these because QuantLib contains their work; oxi-ito does not
ship those parts.
