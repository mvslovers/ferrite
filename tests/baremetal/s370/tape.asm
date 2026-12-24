*
* The 3420 at X'250' (S/370, BC mode): write two files, read them
* forward and backward, space by block and by file, the load point, a
* mode set, a rejected command and the sense bytes 0 and 1.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA32-0021-1 (3803-2/3420 Subsystems Description): the commands
* (p. 22), status (pp. 23-27, 37, 38), sense (pp. 39-49).
*
* The program avoids what the oracle does differently (H26, H41 to
* H44, H226): the motion commands may present channel end and device
* end apart or together, a command may be rejected with condition
* code 1 or in an interruption, the oracle gives no control-unit end
* with a motion command's unit check or unit exception (p. 37; D217
* Q3), and the program reads no further than the recorded data.
*
TAPE     TBEGIN
         MVC   X'78'(8),IOPSW          Our I/O handler
*
* 1: Rewind, write "A" x 80, a tape mark, "B" x 10, a tape mark, and
* rewind.
         TCASE 1
         LA    1,WRITE
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
*
* 2: Read the first block.
         TCASE 2
         LA    1,READA
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         TCHKS CSW+6,2,=H'0'
         CLC   BUF(80),BLOCKA
         TCHKCC 0
*
* 3: The tape mark: unit exception.
         TCASE 3
         LA    1,READ20
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0D'
*
* 4: The short block, with SLI: the residual count.
         TCASE 4
         XC    BUF,BUF
         LA    1,READ20
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         TCHKS CSW+6,2,=H'10'
         CLC   BUF(10),BLOCKB
         TCHKCC 0
*
* 5: Read Backward: the block ends at the data address.
         TCASE 5
         XC    BUF,BUF
         LA    1,READBK
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         CLC   BUF+10(10),BLOCKB
         TCHKCC 0
         TCHKS BUF+9,1,=X'00'
*
* 6: Backspace Block over the tape mark: unit exception (and
* control-unit end, not checked).
         TCASE 6
         LA    1,BSB
         BAL   14,DOIO
         NI    STATUS,X'DF'
         TCHKS STATUS,1,=X'0D'
*
* 7: Backspace File into the load point: unit check; the sense bytes
* show the unit ready at the load point.
         TCASE 7
         LA    1,BSF
         BAL   14,DOIO
         NI    STATUS,X'DF'
         TCHKS STATUS,1,=X'0E'
         LA    1,SENSE
         BAL   14,DOIO
         TCHKS BUF,2,=X'0048'
*
* 8: Forward Space File, Forward Space Block over "B", then over the
* tape mark: unit exception.
         TCASE 8
         LA    1,FSF
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         LA    1,FSB
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         LA    1,FSB
         BAL   14,DOIO
         NI    STATUS,X'DF'
         TCHKS STATUS,1,=X'0D'
*
* 9: Mode Set 6250 BPI and No-op.
         TCASE 9
         LA    1,MODESET
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
*
* 10: Sense ID is not a 3803 command: command reject.
         TCASE 10
         LA    1,SENSEID
         BAL   14,DOIO
         TCHKS STATUS,1,=X'02'
         LA    1,SENSE
         BAL   14,DOIO
         TCHKS BUF,1,=X'80'
*
* 11: Rewind: at the load point again.
         TCASE 11
         LA    1,REWIND
         BAL   14,DOIO
         LA    1,SENSE
         BAL   14,DOIO
         TCHKS BUF,2,=X'0048'
         TEND
*
* DOIO: START I/O of the channel program at GR1 on X'250', then wait
* until the device has presented device end, or unit check without
* channel end. STATUS collects the unit status, CSW the last one.
DOIO     ST    1,X'48'
         XC    CSW,CSW
         MVI   STATUS,0
         SIO   X'250'
         BC    8,DOIOW                 cc 0
         BC    4,DOIOCS                cc 1: status stored
         BAL   14,TFAIL                cc 2 or 3
DOIOCS   OC    STATUS,X'44'
         MVC   CSW+4(2),X'44'
DOIOW    TM    STATUS,X'04'
         BCR   1,14                    Device end
         TM    STATUS,X'08'
         BO    DOIOWT                  Channel end alone: wait
         TM    STATUS,X'02'
         BCR   1,14                    Rejected
DOIOWT   LPSW  WAITPSW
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
WRITE    CCW   X'07',0,X'40',1
         CCW   X'01',BLOCKA,X'40',80
         CCW   X'1F',0,X'40',1
         CCW   X'01',BLOCKB,X'40',10
         CCW   X'1F',0,X'40',1
REWIND   CCW   X'07',0,0,1
READA    CCW   X'02',BUF,0,80
READ20   CCW   X'02',BUF,X'20',20
READBK   CCW   X'0C',BUF+19,X'20',20
BSB      CCW   X'27',0,0,1
BSF      CCW   X'2F',0,0,1
FSF      CCW   X'3F',0,0,1
FSB      CCW   X'37',0,0,1
MODESET  CCW   X'D3',0,X'40',1
         CCW   X'03',0,0,1
SENSEID  CCW   X'E4',BUF,X'20',7
SENSE    CCW   X'04',BUF,0,24
*
BLOCKA   DC    80C'A'
BLOCKB   DC    10C'B'
BUF      DC    XL96'00'
         END
