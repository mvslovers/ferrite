*
* Dynamic address translation (S/370, EC mode, 4K pages, 64K
* segments): LOAD REAL ADDRESS, translated fetches and stores, page-
* and segment-translation exceptions with the translation-exception
* address, INVALIDATE PAGE TABLE ENTRY and PURGE TLB.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA22-7000-10: dynamic address translation (pp. 3-21 to 3-33), LRA
* (p. 10-29), IPTE (p. 10-28), PTLB (p. 10-40), the translation
* exceptions (pp. 6-18, 6-19).
*
* Segment 0 (0-X'FFFF') maps to itself; in segment 1, page 0 maps to
* real X'20000', page 1 is invalid; segments 2 to 15 are invalid.
*
DAT      TBEGIN
*
* Build the tables: the segment table at X'6000', page tables at
* X'6100' and X'6200'.
         L     2,=A(X'6000')
         LA    3,16
         L     4,=X'00000001'          Invalid segment
T0SEG    ST    4,0(2)
         LA    2,4(2)
         BCT   3,T0SEG
         L     2,=A(X'6000')
         MVC   0(4,2),=X'F0006100'     Segment 0: page table X'6100'
         MVC   4(4,2),=X'F0006200'     Segment 1: page table X'6200'
         L     2,=A(X'6100')
         SR    4,4
         LA    3,16
T0PAGE   STH   4,0(2)                  Page n at real n * 4K
         LA    2,2(2)
         LA    4,X'10'(4)
         BCT   3,T0PAGE
         L     2,=A(X'6200')
         MVC   0(4,2),=X'02000218'     Page 0 at X'20000'; page 1 invalid
         LA    3,14
T0INV    STH   4,4(2)                  Pages 2 to 15 invalid (bit 12)
         OI    5(2),X'08'
         LA    2,2(2)
         BCT   3,T0INV
         L     2,=A(X'20000')
         MVC   0(4,2),=X'CAFEBABE'
         LCTL  0,1,CRS
         LPSW  DATPSW                  EC mode, DAT on
*
* 1: LRA of a valid page.
T1       TCASE 1
         L     6,=A(X'10010')
         LRA   2,0(6)
         TCHKCC 0
         TCHKR 2,X'20010'
*
* 2: LRA of an invalid page (cc 2 and the address of the page-table
* entry) and of an invalid segment (cc 1 and the address of the
* segment-table entry).
         TCASE 2
         L     6,=A(X'11000')
         LRA   2,0(6)
         TCHKCC 2
         TCHKR 2,X'6202'
         L     6,=A(X'20000')
         LRA   2,0(6)
         TCHKCC 1
         TCHKR 2,X'6008'
*
* 3: Translated fetch and store.
         TCASE 3
         L     6,=A(X'10000')
         L     2,0(6)
         TCHKR 2,X'CAFEBABE'
         L     3,=X'12345678'
         ST    3,4(6)
*
* 4: Page-translation exception: nullified, with the translation-
* exception address at 144.
         TCASE 4
         L     6,=A(X'11000')
         TEXPECT 17,T4R               Page translation
T4I      L     2,0(6)
         TNOTHERE
T4R      TCHKS X'90',4,=A(X'11000')
         TCHKS X'8C',4,=X'00040011'
         TCHKS X'2C',4,=A(T4I)
*
* 5: Segment-translation exception.
         TCASE 5
         L     6,=A(X'20000')
         TEXPECT 16,T5R               Segment translation
         ST    2,0(6)
         TNOTHERE
T5R      TCHKS X'90',4,=A(X'20000')
         TCHKS X'8E',2,=H'16'
*
* 6: IPTE invalidates the entry; PTLB after making it valid again.
         TCASE 6
         L     4,=A(X'6200')
         L     6,=A(X'10000')
         IPTE  4,6
         TEXPECT 17,T6R
         L     2,0(6)
         TNOTHERE
T6R      NI    1(4),X'F7'              Valid again
         PTLB
         L     2,0(6)
         TCHKR 2,X'CAFEBABE'
         L     2,4(6)
         TCHKR 2,X'12345678'
*
* 7: Back to the BC mode: the store went to real X'20004'.
         TCASE 7
         LPSW  BCPSW
T7B      L     6,=A(X'20004')
         TCHKS 0(6),4,=X'12345678'
         TEND
         DS    0F
CRS      DC    X'00800000'             CR0: 4K pages, 64K segments
         DC    X'00006000'             CR1: segment table X'6000'
DATPSW   DC    0D'0',X'04080000',A(T1)
BCPSW    DC    0D'0',X'00000000',A(T7B)
         END
