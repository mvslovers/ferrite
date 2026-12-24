*
* An interactive program for a 3278 at X'240' (S/370, BC mode): it
* writes a screen with an input field, waits for the operator's
* attention, reads the modified field and writes it back. The test
* (crates/arch-s370/tests/console.rs) is the operator.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA23-0061-2 (3274 Control Unit Description and Programmer's Guide):
* the commands and status (pp. 1-14, 3-5 to 3-10); GA23-0059-4 (3270
* Data Stream Programmer's Reference): the orders and Read Modified.
*
ECHO     TBEGIN
         MVC   X'78'(8),IOPSW          Our I/O handler
*
* 1: Erase/Write: a protected prompt and an input field with the
* cursor; channel end, then device end.
         TCASE 1
         LA    1,EWCCW
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
*
* 2: The operator's attention.
         TCASE 2
         MVI   STATUS,0
T2W      TM    STATUS,X'80'
         BO    T2A
         LPSW  WAITATTN
T2A      TCHKS CSW+4,2,=X'8000'
*
* 3: Read Modified: ENTER, the cursor, the field.
         TCASE 3
         LA    1,RMCCW
         BAL   14,DOIO
         TCHKS BUF,1,=X'7D'
         TCHKS BUF+3,3,=X'11404C'      SBA to row 0, column 12
*
* 4: Write the input back on row 2.
         TCASE 4
         LH    2,CSW+6                 Residual count
         LA    3,94
         SR    3,2                     Characters of the field
         BCTR  3,0
         EX    3,MOVE
         LA    3,1+3+11+1(3)
         STH   3,WRCCW+6               WCC, SBA, text, characters
         LA    1,WRCCW
         BAL   14,DOIO
         TCHKS STATUS,1,=X'0C'
         TEND
*
* DOIO: START I/O of the channel program at GR1 on X'240', then wait
* for device end; STATUS collects the unit status, CSW the last one.
* While no display is ready, START I/O ends with unit check
* (intervention required): DOIO reads the sense byte, waits for the
* device end that the display presents when it becomes ready, and
* starts the program again (GA23-0061-2, Figures 3-4, 3-6). A display
* that became ready before START I/O has that device end pending: START
* I/O stores it with busy and clears it (cc 1, GA22-7000-10 pp. 13-27 to
* 13-31), and DOIO starts the program again. So does a display that
* becomes ready between the unit check and the Sense: the Sense's START
* I/O stores that device end with busy.
DOIO     ST    1,DOIOCAW
DOIOS    MVC   X'48'(4),DOIOCAW
         XC    CSW,CSW
         MVI   STATUS,0
         SIO   X'240'
         BC    8,DOIOW                 cc 0: wait for device end
         BC    4,DOIONR                cc 1: status stored
DOIOCC   BAL   14,TFAIL
DOIONR   TM    X'44',X'02'             Unit check?
         BO    DOIOUC
         TM    X'44',X'04'             Device end pending: ready now
         BO    DOIOS
         B     DOIOCC
DOIOUC   MVC   X'48'(4),=A(SENSECCW)
         MVI   STATUS,0
         SIO   X'240'
         BC    4,DOIONR                cc 1: status stored
         BC    7,DOIOCC
DOIONW   TM    STATUS,X'04'            The sense byte read
         BO    DOIONX
         LPSW  WAITSNS
DOIONX   CLI   SENSE,X'40'             Intervention required?
         BNE   DOIOCC
         MVI   STATUS,0
DOIORW   TM    STATUS,X'04'            Device end: ready now
         BO    DOIOS
         LPSW  WAITRDY
DOIOW    TM    STATUS,X'04'
         BCR   1,14
         LPSW  WAITPSW
*
* The I/O handler: collect the status, resume without the wait state.
IOH      OC    STATUS,X'44'
         MVC   CSW,X'40'
         MVC   IOOLD,X'38'
         NI    IOOLD,X'00'
         NI    IOOLD+1,X'FD'
         LPSW  IOOLD
*
MOVE     MVC   ECHOTXT(0),BUF+6
         DS    0D
IOPSW    DC    X'00000000',A(IOH)
WAITPSW  DC    X'20020000',A(DOIOW)    Channel 2 mask, wait
WAITATTN DC    X'20020000',A(T2W)
WAITSNS  DC    X'20020000',A(DOIONW)
WAITRDY  DC    X'20020000',A(DOIORW)
DOIOCAW  DC    A(0)
IOOLD    DC    D'0'
CSW      DC    D'0'
STATUS   DC    X'00'
*
         DS    0D
EWCCW    CCW   X'05',EWDATA,0,EWLEN
RMCCW    CCW   X'06',BUF,X'20',100
SENSECCW CCW   X'04',SENSE,0,1
WRCCW    CCW   X'01',WRDATA,0,0
EWDATA   DC    X'C3'                   WCC: restore, reset MDT
         DC    X'11',X'4040'           SBA row 0, column 0
         DC    X'1D',X'60'             SF protected
         DC    C'YOUR NAME:'
         DC    X'1D',X'40'             SF unprotected
         DC    X'13'                   IC
         DC    X'11',X'405A',X'1D',X'60'    SBA column 26, SF protected
EWLEN    EQU   *-EWDATA
WRDATA   DC    X'C2'                   WCC: restore
         DC    X'11',X'C260'           SBA row 2, column 0
         DC    C'YOU TYPED: '
ECHOTXT  DC    CL40' '
SENSE    DC    X'00'
BUF      DC    XL100'00'
         END
