*
* Prefixing (S/370): SET PREFIX and STORE PREFIX, real locations 0-4095
* in the prefix area, the prefix area at real location 0, and an
* interruption under a nonzero prefix.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA22-7000-10: prefixing (p. 3-12), SET PREFIX and STORE PREFIX
* (pp. 10-41, 10-51).
*
PREFIX   TBEGIN
*
* 1: The prefix is zero after IPL.
         TCASE 1
         STPX  WORD
         TCHKS WORD,4,=F'0'
*
* 2: Copy absolute 0-4095 (low storage and this program) to X'4000',
* make it the prefix area; bits 0-7 and 20-31 of the operand are
* ignored.
         TCASE 2
         L     2,=A(X'4000')
         L     3,=A(X'1000')
         SR    4,4
         L     5,=A(X'1000')
         MVCL  2,4
         SPX   =X'00004ABC'
         STPX  WORD
         TCHKS WORD,4,=A(X'4000')
*
* 3: Real 0-4095 is absolute X'4000' to X'4FFF', real X'4000' to
* X'4FFF' is absolute 0-4095.
         TCASE 3
         MVI   X'200',X'5A'
         L     6,=A(X'4200')
         TCHKS 0(6),1,=X'00'
         TCHKS X'200',1,=X'5A'
*
* 4: An SVC stores its old PSW in the prefix area.
         TCASE 4
         MVC   X'60'(8),SVCPSW
T4V      SVC   7
         TNOTHERE
T4S      TCHKS X'22',2,=H'7'
*
* 5: Back to prefix zero: what was stored through real 0-4095 is at
* absolute X'4000' to X'4FFF'.
         TCASE 5
         SPX   =F'0'
         STPX  WORD
         TCHKS WORD,4,=F'0'
         TCHKS X'200',1,=X'00'
         L     6,=A(X'4200')
         TCHKS 0(6),1,=X'5A'
         L     6,=A(X'4020')
         TCHKS 2(6),2,=H'7'
         TCHKS X'22',2,=H'0'
*
* 6: SET PREFIX outside storage: addressing exception; with an
* operand not on a word boundary: specification exception.
         TCASE 6
         TEXPECT 5,T6R
         SPX   =X'00FFF000'
         TNOTHERE
T6R      TEXPECT 6,T6S
         SPX   WORD+1
         TNOTHERE
T6S      STPX  WORD
         TCHKS WORD,4,=F'0'
         TEND
         DS    0F
WORD     DC    F'0'
         DC    F'0'
SVCPSW   DC    0D'0',X'00000000',A(T4S)
         END
