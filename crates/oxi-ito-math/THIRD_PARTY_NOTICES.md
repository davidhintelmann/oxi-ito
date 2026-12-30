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

- **Direction numbers for Sobol sequences** by Stephen Joe and Frances Y. Kuo
  (<https://web.maths.unsw.edu.au/~fkuo/sobol/>), the first 1,024 dimensions of
  `new-joe-kuo-6.21201`, in `crates/oxi-ito-math/src/joe_kuo.txt` and compiled into
  the library. They come with this license:

> Copyright (c) 2008, Frances Y. Kuo and Stephen Joe All rights reserved.
>
> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions are met:
>
> * Redistributions of source code must retain the above copyright notice, this
> list of conditions and the following disclaimer.
>
> * Redistributions in binary form must reproduce the above copyright notice,
> this list of conditions and the following disclaimer in the documentation
> and/or other materials provided with the distribution.
>
> * Neither the names of the copyright holders nor the names of the University
> of New South Wales and the University of Waikato and its contributors may be
> used to endorse or promote products derived from this software without
> specific prior written permission.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS ``AS IS'' AND ANY EXPRESS
> OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
> OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO
> EVENT SHALL THE COPYRIGHT HOLDERS BE LIABLE FOR ANY DIRECT, INDIRECT,
> INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
> LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
> PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
> LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
> NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE,
> EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

No code from Numerical Recipes, MINPACK, Peter Jäckel, or Matsumoto and
Nishimura is included, and none of QuantLib's own copy of Sun's functions. QuantLib's
own license mentions some of these because QuantLib contains their work; oxi-ito does
not ship those parts.
