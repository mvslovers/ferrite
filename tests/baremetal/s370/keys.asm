*
* Storage keys and protection (S/370): SET STORAGE KEY, INSERT
* STORAGE KEY, RESET REFERENCE BIT, key-controlled store and fetch
* protection, low-address protection.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA22-7000-10: protection (pp. 3-8 to 3-11), SSK, ISK, RRB (pp.
* 10-27, 10-40, 10-43), the protection exception (p. 6-16).
*
KEYS     TBEGIN
         L     5,=A(X'5000')           A 2K block for the tests
*
* 1: SSK and ISK in the BC mode: the key and the fetch-protection bit.
         TCASE 1
         LA    2,X'36'                 Key 3, reference and change bits
         SSK   2,5
         L     4,=X'FFFFFFFF'
         ISK   4,5
         TCHKR 4,X'FFFFFF30'
*
* 2: Store protection: key 3 may store, key 2 may not; the store is
* suppressed.
         TCASE 2
         L     1,=X'01020304'
         SPKA  X'30'
         ST    1,0(5)
         SPKA  0
         TCHKS 0(5),4,=X'01020304'
         TEXPECT 4,T2R
         SPKA  X'20'
         ST    5,0(5)
         TNOTHERE
T2R      SPKA  0
         TCHKS 0(5),4,=X'01020304'
         TCHKS X'2A',2,=H'4'
*
* 3: Fetch protection: with the fetch-protection bit, key 2 may not
* fetch; without it, it may.
         TCASE 3
         LA    2,X'38'
         SSK   2,5
         TEXPECT 4,T3R
         SPKA  X'20'
         L     6,0(5)
         TNOTHERE
T3R      SPKA  0
         LA    2,X'30'
         SSK   2,5
         SR    6,6
         SPKA  X'20'
         L     6,0(5)
         SPKA  0
         TCHKR 6,X'01020304'
*
* 4: RESET REFERENCE BIT: the condition code gives the reference and
* change bits before.
         TCASE 4
         LA    2,X'30'
         SSK   2,5
         ST    1,0(5)                  Reference and change
         RRB   0(5)
         TCHKCC 3
         RRB   0(5)
         TCHKCC 1
         LA    2,X'30'
         SSK   2,5
         RRB   0(5)
         TCHKCC 0
*
* 5: ISK in the EC mode also gives the reference and change bits.
         TCASE 5
         LPSW  ECPSW
T5E      ST    1,0(5)
         ISK   4,5
         N     4,=F'255'
         TCHKR 4,X'36'
         LPSW  BCPSW
*
* 6: Low-address protection: with CR0 bit 3, stores to 0-511 are
* protected even with key 0; 512 is not.
         TCASE 6
T6B      STCTL 0,0,CR0
         OI    CR0,X'10'
         LCTL  0,0,CR0
         TEXPECT 4,T6R
         MVI   X'100',1
         TNOTHERE
T6R      MVI   X'200',1
         NI    CR0,X'EF'
         LCTL  0,0,CR0
         TCHKS X'100',1,=X'00'
         TCHKS X'200',1,=X'01'
         TEND
         DS    0F
CR0      DC    F'0'
ECPSW    DC    0D'0',X'00080000',A(T5E)
BCPSW    DC    0D'0',X'00000000',A(T6B)
         END
