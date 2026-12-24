*
* PSW and program interruptions in the BC and EC modes (S/370).
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA22-7000-10: SSM, STNSM, STOSM (pp. 10-42, 10-50), INSERT PSW KEY
* and SET PSW KEY FROM ADDRESS (pp. 10-27, 10-44), the program-
* interruption codes and the ILC (pp. 6-7, 6-14), the BC and EC PSW
* formats (pp. 4-4 to 4-7), SUPERVISOR CALL (p. 6-36).
*
PSW      TBEGIN
*
* 1: STOSM and STNSM in the BC mode, without the external mask.
         TCASE 1
         STOSM MASK1,X'FC'
         STNSM MASK2,X'00'
         TCHKS MASK1,1,=X'00'
         TCHKS MASK2,1,=X'FC'
*
* 2: SSM.
         TCASE 2
         SSM   =X'C0'
         STNSM MASK1,X'00'
         TCHKS MASK1,1,=X'C0'
*
* 3: IPK and SPKA.
         TCASE 3
         L     2,=X'FFFFFFFF'
         IPK
         TCHKR 2,X'FFFFFF00'
         SPKA  X'30'                   Key 3: no stores until key 0
         IPK
         SPKA  0
         TCHKR 2,X'FFFFFF30'
*
* 4: Operation exception in the BC mode: the code and the ILC in the
* old PSW, the instruction address after the instruction.
         TCASE 4
         TEXPECT 1,T4R
T4I      DC    H'0'
         TNOTHERE
T4R      TCHKS X'2A',2,=H'1'
         TCHKS X'2C',1,=X'40'          ILC 1, CC 0, no program mask
         TCHKS X'2D',3,=AL3(T4I+2)
*
* 5: Privileged operation in the problem state, then SVC back to
* the supervisor state.
         TCASE 5
         MVC   X'60'(8),SVCPSW
         LPSW  PROBPSW
T5P      TEXPECT 2,T5R
         SSM   =X'00'
         TNOTHERE
T5R      TCHKS X'2A',2,=H'2'
         TCHKS X'2C',1,=X'80'          ILC 2
T5V      SVC   X'42'
         TNOTHERE
T5S      TCHKS X'22',2,=H'66'          SVC old PSW: the code
         TCHKS X'24',1,=X'40'          ILC 1, CC 0
         TCHKS X'25',3,=AL3(T5V+2)
         TCHKS X'21',1,=X'01'          problem state
*
* 6: EC mode: specification exception of an odd register pair, the
* code and the ILC at 140-143, the old PSW in the EC format.
         TCASE 6
         LPSW  ECPSW
T6E      TEXPECT 6,T6R
T6I      D     1,=F'1'
         TNOTHERE
T6R      TCHKS X'8C',4,=X'00040006'    ILC 2, code 6
         TCHKS X'28',2,=X'0008'        EC mode
         TCHKS X'2C',4,=A(T6I+4)
*
* 7: Fixed-point overflow: with the mask on, an interruption with the
* condition code 3; with the mask off none.
         TCASE 7
         L     3,=X'7FFFFFFF'
         L     4,=X'7FFFFFFF'
         L     5,=X'08000000'          Fixed-point overflow mask
         SPM   5
         TEXPECT 8,T7R
         AR    3,3
         TNOTHERE
T7R      TCHKS X'8C',4,=X'00020008'
         TCHKS X'2A',1,=X'38'          CC 3, program mask 8 (EC mode)
         SR    5,5
         SPM   5
         AR    4,4
         TCHKCC 3
*
* 8: Back to the BC mode.
         TCASE 8
         LPSW  BCPSW
T8B      STNSM MASK1,X'00'
         TCHKS MASK1,1,=X'00'
         TEND
MASK1    DC    X'00'
MASK2    DC    X'00'
SVCPSW   DC    0D'0',X'00000000',A(T5S)
PROBPSW  DC    0D'0',X'00010000',A(T5P)
ECPSW    DC    0D'0',X'00080000',A(T6E)
BCPSW    DC    0D'0',X'00000000',A(T8B)
         END
