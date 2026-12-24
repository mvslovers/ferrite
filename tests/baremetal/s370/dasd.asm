*
* The 3330 at X'230' (S/370, BC mode): format a track with keyed,
* unkeyed and end-of-file records, then search, read and update them;
* no record found, multitrack, end of cylinder, the home address, R0,
* Erase and the format writes under a file mask.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA26-1592-5 (3830 Storage Control Model 1 and 3330 Disk Storage):
* the commands (p. 21), status (pp. 14-16), searches (pp. 34-40),
* reads and writes (pp. 41-60), sense (pp. 49, 86-91).
*
* The program avoids what the oracle does differently (H26, H33 to
* H40): every channel program is started by START I/O with condition
* code 0, and the program waits until the device has presented device
* end, with channel end before or with it.
*
DASD     TBEGIN
         MVC   X'78'(8),IOPSW          Our I/O handler
*
* 1: Seek to cylinder 1 and back: device end follows.
         TCASE 1
         LA    1,SEEK1
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         LA    1,SEEK0
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
*
* 2: Format cylinder 0, head 5: R1 with a key, R2 without, R3 the end
* of file.
         TCASE 2
         LA    1,FORMAT
         BAL   14,DOIO
         TCHKS CSW+1,3,=AL3(FORMAT+48)
         TCHKS CSW+4,4,=X'0C000000'
*
* 3: Search ID Equal R1 in a loop, Read Key and Data.
         TCASE 3
         LA    1,READR1
         BAL   14,DOIO
         TCHKS CSW+1,3,=AL3(READR1+32)
         TCHKS CSW+4,4,=X'0C000000'
         CLC   BUF(8),R1KEY
         TCHKCC 0
         CLC   BUF+8(80),R1DATA
         TCHKCC 0
*
* 4: Search Key Equal in a loop, Read Data of the same record.
         TCASE 4
         XC    BUF,BUF
         LA    1,READKEY
         BAL   14,DOIO
         TCHKS CSW+4,4,=X'0C000000'
         CLC   BUF(80),R1DATA
         TCHKCC 0
*
* 5: Read Count three times; Read Count, Key and Data of R3: unit
* exception for the end of file.
         TCASE 5
         LA    1,COUNTS
         BAL   14,DOIO
         TCHKS BUF,8,=X'0000000501080050'
         TCHKS BUF+8,8,=X'0000000502000064'
         TCHKS BUF+16,8,=X'0000000503000000'
         LA    1,READR3
         BAL   14,DOIO
         TCHKS CSW+4,1,=X'0D'
*
* 6: Write Data updates R2.
         TCASE 6
         LA    1,UPDATE
         BAL   14,DOIO
         TCHKS CSW+4,4,=X'0C000000'
         XC    BUF,BUF
         LA    1,READR2
         BAL   14,DOIO
         CLC   BUF(100),R2NEW
         TCHKCC 0
*
* 7: No record found at the second index point; the sense bytes.
         TCASE 7
         LA    1,NOREC
         BAL   14,DOIO
         TCHKS CSW+1,3,=AL3(NOREC+16)
         TCHKS CSW+4,1,=X'0E'
         LA    1,SENSE
         BAL   14,DOIO
         TCHKS BUF,8,=X'0008000038000500'
*
* 8: Read Home Address and Read R0.
         TCASE 8
         LA    1,READHA
         BAL   14,DOIO
         TCHKS BUF,5,=X'0000000005'
         TCHKS BUF+8,8,=X'0000000500000008'
*
* 9: Multitrack: from head 4, Search ID Equal finds R1 of head 5; from
* head 18, end of cylinder.
         TCASE 9
         XC    BUF,BUF
         LA    1,MTREAD
         BAL   14,DOIO
         TCHKS CSW+4,4,=X'0C000000'
         CLC   BUF(80),R1DATA
         TCHKCC 0
         LA    1,MTEND
         BAL   14,DOIO
         TCHKS CSW+4,1,=X'0E'
         LA    1,SENSE
         BAL   14,DOIO
         TCHKS BUF,8,=X'0020000038001200'
*
* 10: Erase after R1: Read Count finds R1 again.
         TCASE 10
         LA    1,ERASE
         BAL   14,DOIO
         TCHKS CSW+4,4,=X'0C000000'
         LA    1,COUNT2
         BAL   14,DOIO
         TCHKS BUF,8,=X'0000000501080050'
         TCHKS BUF+8,8,=X'0000000501080050'
*
* 11: Write Home Address, R0 and R1 under a file mask that permits
* them, on cylinder 1, head 3; read them back.
         TCASE 11
         LA    1,WRITEHA
         BAL   14,DOIO
         TCHKS CSW+4,4,=X'0C000000'
         XC    BUF,BUF
         LA    1,READ13
         BAL   14,DOIO
         TCHKS BUF,5,=X'0000010003'
         TCHKS BUF+8,8,=X'0001000301000002'
         TCHKS BUF+16,2,=C'OK'
         LA    1,SEEK0
         BAL   14,DOIO
         TEND
*
* DOIO: START I/O of the channel program at GR1 on X'230', then wait
* until the device has presented device end. STATUS has the unit status
* of all interruptions, CSW the last CSW.
DOIO     ST    1,X'48'                 The CAW
         XC    CSW,CSW
         MVI   STATUS,0
         SIO   X'230'
         BC    7,DOIOCC
DOIOW    TM    STATUS,X'04'
         BCR   1,14                    Device end
         LPSW  WAITPSW
DOIOCC   BAL   14,TFAIL                Condition code not 0
*
* The I/O handler: collect the status, resume without the wait state.
IOH      OC    STATUS,X'44'
         MVC   CSW,X'40'
         MVC   IOOLD,X'38'
         NI    IOOLD,X'00'
         NI    IOOLD+1,X'FD'
         LPSW  IOOLD
*
         DS    0D
IOPSW    DC    X'00000000',A(IOH)
WAITPSW  DC    X'20020000',A(DOIOW)    Channel 2 mask, wait
IOOLD    DC    D'0'
CSW      DC    D'0'
STATUS   DC    X'00'
*
* Channel programs.
         DS    0D
SEEK1    CCW   X'07',ARG1,0,6
SEEK0    CCW   X'07',ARG05,0,6
FORMAT   CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID0,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'1D',R1REC,X'40',8+8+80
         CCW   X'1D',R2REC,X'40',8+100
         CCW   X'1D',R3REC,0,8
READR1   CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID1,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'0E',BUF,0,88
READKEY  CCW   X'07',ARG05,X'40',6
         CCW   X'29',R1KEY,X'40',8
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,0,80
COUNTS   CCW   X'07',ARG05,X'40',6
         CCW   X'12',BUF,X'40',8
         CCW   X'12',BUF+8,X'40',8
         CCW   X'12',BUF+16,0,8
READR3   CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID3,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,X'20',80
UPDATE   CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID2,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'05',R2NEW,0,100
READR2   CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID2,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,0,100
NOREC    CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID9,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,X'20',80
SENSE    CCW   X'04',BUF,0,24
READHA   CCW   X'07',ARG05,X'40',6
         CCW   X'1A',BUF,X'40',5
         CCW   X'16',BUF+8,0,16
MTREAD   CCW   X'07',ARG04,X'40',6
         CCW   X'B1',ID1,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,0,80
MTEND    CCW   X'07',ARG018,X'40',6
         CCW   X'B1',ID9,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'06',BUF,X'20',80
ERASE    CCW   X'07',ARG05,X'40',6
         CCW   X'31',ID1,X'40',5
         CCW   X'08',*-8,0,1
         CCW   X'11',ZEROS,0,8
COUNT2   CCW   X'07',ARG05,X'40',6
         CCW   X'12',BUF,X'40',8
         CCW   X'12',BUF+8,0,8
WRITEHA  CCW   X'1F',MASKC0,X'40',1
         CCW   X'07',ARG13,X'40',6
         CCW   X'19',HA13,X'40',5
         CCW   X'15',R013,X'40',16
         CCW   X'1D',R113,0,10
READ13   CCW   X'07',ARG13,X'40',6
         CCW   X'1A',BUF,X'40',5
         CCW   X'1E',BUF+8,0,10
*
* Arguments and records.
ARG1     DC    X'000000010000'
ARG05    DC    X'000000000005'
ARG04    DC    X'000000000004'
ARG018   DC    X'000000000012'
ARG13    DC    X'000000010003'
ID0      DC    X'0000000500'
ID1      DC    X'0000000501'
ID2      DC    X'0000000502'
ID3      DC    X'0000000503'
ID9      DC    X'0000000509'
MASKC0   DC    X'C0'
HA13     DC    X'0000010003'
R013     DC    X'0001000300000008',XL8'00'
R113     DC    X'0001000301000002',C'OK'
R1REC    DC    X'0000000501080050'
R1KEY    DC    CL8'FERRITE1'
R1DATA   DC    CL80'RECORD ONE OF THE BARE-METAL DASD TEST'
R2REC    DC    X'0000000502000064'
R2DATA   DC    CL100'RECORD TWO'
R3REC    DC    X'0000000503000000'
R2NEW    DC    CL100'RECORD TWO, UPDATED BY WRITE DATA'
ZEROS    DC    XL8'00'
BUF      DC    XL128'00'
         END
