// Names from N64Recomp symbol_lists.cpp (598ce20): reimplemented_funcs and
// ignored_funcs, which generated code reaches as NAME_recomp.
// E20 (#4): the services a zero-prepared-code run binds by address.
#include <cstdint>
#include "recomp.h"

extern "C" __attribute__((weak)) void __osInitialize_common_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osInitialize_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetMemSize_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osAiGetLength_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osAiGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osAiSetFrequency_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osAiSetNextBuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSetXScale_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSetYScale_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osCreateViManager_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViBlack_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSetSpecialFeatures_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetCurrentFramebuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetNextFramebuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSwapBuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSetMode_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViSetEvent_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osDpSetNextBuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSpTaskLoad_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSpTaskStartGo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSpTaskYield_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSpTaskYielded_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpSetPc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContStartReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContGetReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContStartQuery_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContGetQuery_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContSetCh_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEepromProbe_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEepromWrite_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEepromLongWrite_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEepromRead_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEepromLongRead_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osMotorAccess_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osMotorInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osMotorStart_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osMotorStop_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsInitPak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsFreeBlocks_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsAllocateFile_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsDeleteFile_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsFileState_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsFindFile_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsReadWriteFile_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osCartRomInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osCreatePiManager_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashReadStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashReadId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashClearStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashAllErase_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashAllEraseThrough_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashSectorErase_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashSectorEraseThrough_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashCheckEraseEnd_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashWriteBuffer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashWriteArray_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashReadArray_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osFlashChange_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osCreateThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osStartThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osStopThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osDestroyThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetThreadPri_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetThreadPri_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetThreadId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osCreateMesgQueue_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osRecvMesg_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSendMesg_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osJamMesg_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetEventMesg_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetTime_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetTime_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetTimer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osStopTimer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceSetWord_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceCheckWord_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceStopReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceMaskDictionary_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceStartReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceControlGain_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceGetReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVoiceClearDictionary_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetIntMask_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osDisableInt_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osRestoreInt_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osVirtualToPhysical_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetCount_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetFpcCsr_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osInvalDCache_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osInvalICache_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osWritebackDCache_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osWritebackDCacheAll_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void is_proutSyncPrintf_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __checkHardware_msp_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __checkHardware_kmc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __checkHardware_isv_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osInitialize_msp_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osInitialize_kmc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osInitialize_isv_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osRdbSend_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_div_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_div_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_mul_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_rem_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_to_d_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_to_f_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __createSpeedParam_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osAiDeviceBusy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViFade_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetCurrentField_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetCurrentLine_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetCurrentMode_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osViRepeatLine_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void viMgrMain_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osViInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osViSwapContext_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osViGetCurrentContext_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osDpGetCounters_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osDpSetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osDpGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osDpDeviceBusy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpDeviceBusy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSpSetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osContReset_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContAddressCrc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContDataCrc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContGetInitData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContRamRead_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContRamWrite_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osContChannelReset_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEepStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void _MakeMotorData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osCheckId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osCheckPackId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsRWInode_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osRepairPackId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsSelectBank_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void ramromMain_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsChecker_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsGetLabel_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsIsPlug_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsNumFiles_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPfsRepairId_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackEepReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackEepWriteData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackRamReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackRamWriteData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackReadData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPackRequestData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsGetInitData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsGetOneChannelData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsRequestData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsRequestOneChannel_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsCreateAccessQueue_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsCheckRamArea_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPfsGetNextPage_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiDeviceBusy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiCreateAccessQueue_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiGetAccess_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSiRelAccess_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osLeoDiskInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osDevMgrMain_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiGetCmdQueue_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiGetDeviceType_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osPiRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osEPiRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEPiRawStartDma_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEPiRawReadIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEPiRawWriteIo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiDeviceBusy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiCreateAccessQueue_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiGetAccess_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPiRelAccess_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osLeoAbnormalResume_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osLeoInterrupt_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osLeoResume_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osYieldThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osDequeueThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osStartTimer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osInsertTimer_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osTimerInterrupt_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osTimerServicesInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetTimerIntr_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceCheckResult_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceContRead36_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceContWrite20_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceContWrite4_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceContRead2_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceSetADConverter_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceContDataCrc_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osVoiceGetStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void corrupted_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void corrupted_init_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osExceptionPreamble_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osException_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ptExceptionPreamble_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ptException_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void send_mesg_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void handle_CpU_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEnqueueAndYield_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osEnqueueThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osPopThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osNop_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osDispatchThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osCleanupThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetCurrFaultedThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetNextFaultedThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osGetIntMask_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetGlobalIntMask_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osResetGlobalIntMask_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osMapTLB_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osUnmapTLB_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osUnmapTLBAll_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osSetTLBASID_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void osMapTLBRdb_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetTLBHi_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetTLBLo0_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetTLBLo1_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetTLBPageMask_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetTLBASID_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osProbeTLB_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetCount_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetSR_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetSR_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetCause_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetCause_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetCompare_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetCompare_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetConfig_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetConfig_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osSetWatchLo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __osGetWatchLo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rspbootTextStart_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void gspF3DEX2_fifoTextStart_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void gspS2DEX2_fifoTextStart_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void gspL3DEX2_fifoTextStart_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void msp_proutSyncPrintf_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void kmc_proutSyncPrintf_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void isPrintfInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __isExpJP_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __isExp_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSendData_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonWriteMem_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonReadWordAt_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonWriteWordTo_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetSRegs_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetVRegs_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonStopThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetThreadStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetVRegs_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonHitSpBreak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonRunThread_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonClearBreak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetBranchTarget_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetSRegs_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetBreak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonReadMem_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonCopyWords_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonExecute_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetExceptionStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetExeName_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetFRegisters_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetGRegisters_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetRegionCount_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetRegions_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetRegisterContents_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonGetTCB_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonHitBreak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonHitCpuFault_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonIdleRCP_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonInit_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonIOflush_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonIOhandler_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonIOputw_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonListBreak_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonListProcesses_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonListThreads_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonLoadProgram_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonMaskIdleThreadInts_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonMemcpy_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonPanic_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonRCPrunning_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonRunRCP_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSendFault_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSendHeader_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSendReply_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetComm_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetFault_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetFRegisters_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetGRegisters_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonSetSingleStep_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonStepRCP_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonStopUserThreads_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmonThreadStatus_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __rmon_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rmonFindFaultedThreads_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rmonMain_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rmonPrintf_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rmonGetRcpRegister_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void kdebugserver_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void send_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_lshift_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_mod_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_rem_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_rshift_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_divremi_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ull_rshift_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __d_to_ll_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __f_to_ll_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __d_to_ull_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __f_to_ull_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_to_d_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void __ll_to_f_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void setjmp_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void longjmp_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void func_8025C29C_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void func_8025C240_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void func_8025C288_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void LoadStoreSU_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void LoadStoreVU_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void SetUpForRCPop_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void CleanupFromRCPop_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void SetTempBreakpoint_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void ClearTempBreakpoint_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void IsJump_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void rmonSendBreakMessage_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void string_to_u32_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void send_packet_recomp(uint8_t*, recomp_context*);
extern "C" __attribute__((weak)) void clear_IP6_recomp(uint8_t*, recomp_context*);

struct E20Service { const char* name; recomp_func_t* func; };
extern "C" const E20Service e20_services[] = {
    {"__osInitialize_common", __osInitialize_common_recomp},
    {"osInitialize", osInitialize_recomp},
    {"osGetMemSize", osGetMemSize_recomp},
    {"osAiGetLength", osAiGetLength_recomp},
    {"osAiGetStatus", osAiGetStatus_recomp},
    {"osAiSetFrequency", osAiSetFrequency_recomp},
    {"osAiSetNextBuffer", osAiSetNextBuffer_recomp},
    {"osViSetXScale", osViSetXScale_recomp},
    {"osViSetYScale", osViSetYScale_recomp},
    {"osCreateViManager", osCreateViManager_recomp},
    {"osViBlack", osViBlack_recomp},
    {"osViSetSpecialFeatures", osViSetSpecialFeatures_recomp},
    {"osViGetCurrentFramebuffer", osViGetCurrentFramebuffer_recomp},
    {"osViGetNextFramebuffer", osViGetNextFramebuffer_recomp},
    {"osViSwapBuffer", osViSwapBuffer_recomp},
    {"osViSetMode", osViSetMode_recomp},
    {"osViSetEvent", osViSetEvent_recomp},
    {"osDpSetNextBuffer", osDpSetNextBuffer_recomp},
    {"osSpTaskLoad", osSpTaskLoad_recomp},
    {"osSpTaskStartGo", osSpTaskStartGo_recomp},
    {"osSpTaskYield", osSpTaskYield_recomp},
    {"osSpTaskYielded", osSpTaskYielded_recomp},
    {"__osSpSetPc", __osSpSetPc_recomp},
    {"osContInit", osContInit_recomp},
    {"osContStartReadData", osContStartReadData_recomp},
    {"osContGetReadData", osContGetReadData_recomp},
    {"osContStartQuery", osContStartQuery_recomp},
    {"osContGetQuery", osContGetQuery_recomp},
    {"osContSetCh", osContSetCh_recomp},
    {"osEepromProbe", osEepromProbe_recomp},
    {"osEepromWrite", osEepromWrite_recomp},
    {"osEepromLongWrite", osEepromLongWrite_recomp},
    {"osEepromRead", osEepromRead_recomp},
    {"osEepromLongRead", osEepromLongRead_recomp},
    {"__osMotorAccess", __osMotorAccess_recomp},
    {"osMotorInit", osMotorInit_recomp},
    {"osMotorStart", osMotorStart_recomp},
    {"osMotorStop", osMotorStop_recomp},
    {"osPfsInitPak", osPfsInitPak_recomp},
    {"osPfsFreeBlocks", osPfsFreeBlocks_recomp},
    {"osPfsAllocateFile", osPfsAllocateFile_recomp},
    {"osPfsDeleteFile", osPfsDeleteFile_recomp},
    {"osPfsFileState", osPfsFileState_recomp},
    {"osPfsFindFile", osPfsFindFile_recomp},
    {"osPfsReadWriteFile", osPfsReadWriteFile_recomp},
    {"osCartRomInit", osCartRomInit_recomp},
    {"osCreatePiManager", osCreatePiManager_recomp},
    {"osPiReadIo", osPiReadIo_recomp},
    {"osPiStartDma", osPiStartDma_recomp},
    {"osEPiStartDma", osEPiStartDma_recomp},
    {"osPiGetStatus", osPiGetStatus_recomp},
    {"osEPiRawStartDma", osEPiRawStartDma_recomp},
    {"osEPiReadIo", osEPiReadIo_recomp},
    {"osFlashInit", osFlashInit_recomp},
    {"osFlashReadStatus", osFlashReadStatus_recomp},
    {"osFlashReadId", osFlashReadId_recomp},
    {"osFlashClearStatus", osFlashClearStatus_recomp},
    {"osFlashAllErase", osFlashAllErase_recomp},
    {"osFlashAllEraseThrough", osFlashAllEraseThrough_recomp},
    {"osFlashSectorErase", osFlashSectorErase_recomp},
    {"osFlashSectorEraseThrough", osFlashSectorEraseThrough_recomp},
    {"osFlashCheckEraseEnd", osFlashCheckEraseEnd_recomp},
    {"osFlashWriteBuffer", osFlashWriteBuffer_recomp},
    {"osFlashWriteArray", osFlashWriteArray_recomp},
    {"osFlashReadArray", osFlashReadArray_recomp},
    {"osFlashChange", osFlashChange_recomp},
    {"osCreateThread", osCreateThread_recomp},
    {"osStartThread", osStartThread_recomp},
    {"osStopThread", osStopThread_recomp},
    {"osDestroyThread", osDestroyThread_recomp},
    {"osSetThreadPri", osSetThreadPri_recomp},
    {"osGetThreadPri", osGetThreadPri_recomp},
    {"osGetThreadId", osGetThreadId_recomp},
    {"osCreateMesgQueue", osCreateMesgQueue_recomp},
    {"osRecvMesg", osRecvMesg_recomp},
    {"osSendMesg", osSendMesg_recomp},
    {"osJamMesg", osJamMesg_recomp},
    {"osSetEventMesg", osSetEventMesg_recomp},
    {"osGetTime", osGetTime_recomp},
    {"osSetTime", osSetTime_recomp},
    {"osSetTimer", osSetTimer_recomp},
    {"osStopTimer", osStopTimer_recomp},
    {"osVoiceSetWord", osVoiceSetWord_recomp},
    {"osVoiceCheckWord", osVoiceCheckWord_recomp},
    {"osVoiceStopReadData", osVoiceStopReadData_recomp},
    {"osVoiceInit", osVoiceInit_recomp},
    {"osVoiceMaskDictionary", osVoiceMaskDictionary_recomp},
    {"osVoiceStartReadData", osVoiceStartReadData_recomp},
    {"osVoiceControlGain", osVoiceControlGain_recomp},
    {"osVoiceGetReadData", osVoiceGetReadData_recomp},
    {"osVoiceClearDictionary", osVoiceClearDictionary_recomp},
    {"osSetIntMask", osSetIntMask_recomp},
    {"__osDisableInt", __osDisableInt_recomp},
    {"__osRestoreInt", __osRestoreInt_recomp},
    {"osVirtualToPhysical", osVirtualToPhysical_recomp},
    {"osGetCount", osGetCount_recomp},
    {"__osSetFpcCsr", __osSetFpcCsr_recomp},
    {"osInvalDCache", osInvalDCache_recomp},
    {"osInvalICache", osInvalICache_recomp},
    {"osWritebackDCache", osWritebackDCache_recomp},
    {"osWritebackDCacheAll", osWritebackDCacheAll_recomp},
    {"is_proutSyncPrintf", is_proutSyncPrintf_recomp},
    {"__checkHardware_msp", __checkHardware_msp_recomp},
    {"__checkHardware_kmc", __checkHardware_kmc_recomp},
    {"__checkHardware_isv", __checkHardware_isv_recomp},
    {"__osInitialize_msp", __osInitialize_msp_recomp},
    {"__osInitialize_kmc", __osInitialize_kmc_recomp},
    {"__osInitialize_isv", __osInitialize_isv_recomp},
    {"__osRdbSend", __osRdbSend_recomp},
    {"__ull_div", __ull_div_recomp},
    {"__ll_div", __ll_div_recomp},
    {"__ll_mul", __ll_mul_recomp},
    {"__ull_rem", __ull_rem_recomp},
    {"__ull_to_d", __ull_to_d_recomp},
    {"__ull_to_f", __ull_to_f_recomp},
    {"__createSpeedParam", __createSpeedParam_recomp},
    {"__osAiDeviceBusy", __osAiDeviceBusy_recomp},
    {"osViFade", osViFade_recomp},
    {"osViGetCurrentField", osViGetCurrentField_recomp},
    {"osViGetCurrentLine", osViGetCurrentLine_recomp},
    {"osViGetCurrentMode", osViGetCurrentMode_recomp},
    {"osViGetStatus", osViGetStatus_recomp},
    {"osViRepeatLine", osViRepeatLine_recomp},
    {"viMgrMain", viMgrMain_recomp},
    {"__osViInit", __osViInit_recomp},
    {"__osViSwapContext", __osViSwapContext_recomp},
    {"__osViGetCurrentContext", __osViGetCurrentContext_recomp},
    {"osDpGetCounters", osDpGetCounters_recomp},
    {"osDpSetStatus", osDpSetStatus_recomp},
    {"osDpGetStatus", osDpGetStatus_recomp},
    {"__osDpDeviceBusy", __osDpDeviceBusy_recomp},
    {"__osSpDeviceBusy", __osSpDeviceBusy_recomp},
    {"__osSpGetStatus", __osSpGetStatus_recomp},
    {"__osSpRawStartDma", __osSpRawStartDma_recomp},
    {"__osSpRawReadIo", __osSpRawReadIo_recomp},
    {"__osSpRawWriteIo", __osSpRawWriteIo_recomp},
    {"__osSpSetStatus", __osSpSetStatus_recomp},
    {"osContReset", osContReset_recomp},
    {"__osContAddressCrc", __osContAddressCrc_recomp},
    {"__osContDataCrc", __osContDataCrc_recomp},
    {"__osContGetInitData", __osContGetInitData_recomp},
    {"__osContRamRead", __osContRamRead_recomp},
    {"__osContRamWrite", __osContRamWrite_recomp},
    {"__osContChannelReset", __osContChannelReset_recomp},
    {"__osEepStatus", __osEepStatus_recomp},
    {"_MakeMotorData", _MakeMotorData_recomp},
    {"__osCheckId", __osCheckId_recomp},
    {"__osCheckPackId", __osCheckPackId_recomp},
    {"__osGetId", __osGetId_recomp},
    {"__osPfsRWInode", __osPfsRWInode_recomp},
    {"__osRepairPackId", __osRepairPackId_recomp},
    {"__osPfsSelectBank", __osPfsSelectBank_recomp},
    {"ramromMain", ramromMain_recomp},
    {"osPfsChecker", osPfsChecker_recomp},
    {"osPfsGetLabel", osPfsGetLabel_recomp},
    {"osPfsInit", osPfsInit_recomp},
    {"osPfsIsPlug", osPfsIsPlug_recomp},
    {"osPfsNumFiles", osPfsNumFiles_recomp},
    {"osPfsRepairId", osPfsRepairId_recomp},
    {"__osPackEepReadData", __osPackEepReadData_recomp},
    {"__osPackEepWriteData", __osPackEepWriteData_recomp},
    {"__osPackRamReadData", __osPackRamReadData_recomp},
    {"__osPackRamWriteData", __osPackRamWriteData_recomp},
    {"__osPackReadData", __osPackReadData_recomp},
    {"__osPackRequestData", __osPackRequestData_recomp},
    {"__osPfsGetInitData", __osPfsGetInitData_recomp},
    {"__osPfsGetOneChannelData", __osPfsGetOneChannelData_recomp},
    {"__osPfsGetStatus", __osPfsGetStatus_recomp},
    {"__osPfsRequestData", __osPfsRequestData_recomp},
    {"__osPfsRequestOneChannel", __osPfsRequestOneChannel_recomp},
    {"__osPfsCreateAccessQueue", __osPfsCreateAccessQueue_recomp},
    {"__osPfsCheckRamArea", __osPfsCheckRamArea_recomp},
    {"__osPfsGetNextPage", __osPfsGetNextPage_recomp},
    {"__osSiDeviceBusy", __osSiDeviceBusy_recomp},
    {"__osSiGetStatus", __osSiGetStatus_recomp},
    {"__osSiRawStartDma", __osSiRawStartDma_recomp},
    {"__osSiRawReadIo", __osSiRawReadIo_recomp},
    {"__osSiRawWriteIo", __osSiRawWriteIo_recomp},
    {"__osSiCreateAccessQueue", __osSiCreateAccessQueue_recomp},
    {"__osSiGetAccess", __osSiGetAccess_recomp},
    {"__osSiRelAccess", __osSiRelAccess_recomp},
    {"osLeoDiskInit", osLeoDiskInit_recomp},
    {"__osDevMgrMain", __osDevMgrMain_recomp},
    {"osPiGetCmdQueue", osPiGetCmdQueue_recomp},
    {"osPiWriteIo", osPiWriteIo_recomp},
    {"osEPiGetDeviceType", osEPiGetDeviceType_recomp},
    {"osEPiWriteIo", osEPiWriteIo_recomp},
    {"osPiRawStartDma", osPiRawStartDma_recomp},
    {"osPiRawReadIo", osPiRawReadIo_recomp},
    {"osPiRawWriteIo", osPiRawWriteIo_recomp},
    {"osEPiRawReadIo", osEPiRawReadIo_recomp},
    {"osEPiRawWriteIo", osEPiRawWriteIo_recomp},
    {"__osPiRawStartDma", __osPiRawStartDma_recomp},
    {"__osPiRawReadIo", __osPiRawReadIo_recomp},
    {"__osPiRawWriteIo", __osPiRawWriteIo_recomp},
    {"__osEPiRawStartDma", __osEPiRawStartDma_recomp},
    {"__osEPiRawReadIo", __osEPiRawReadIo_recomp},
    {"__osEPiRawWriteIo", __osEPiRawWriteIo_recomp},
    {"__osPiDeviceBusy", __osPiDeviceBusy_recomp},
    {"__osPiCreateAccessQueue", __osPiCreateAccessQueue_recomp},
    {"__osPiGetAccess", __osPiGetAccess_recomp},
    {"__osPiRelAccess", __osPiRelAccess_recomp},
    {"__osLeoAbnormalResume", __osLeoAbnormalResume_recomp},
    {"__osLeoInterrupt", __osLeoInterrupt_recomp},
    {"__osLeoResume", __osLeoResume_recomp},
    {"osYieldThread", osYieldThread_recomp},
    {"__osDequeueThread", __osDequeueThread_recomp},
    {"osStartTimer", osStartTimer_recomp},
    {"__osInsertTimer", __osInsertTimer_recomp},
    {"__osTimerInterrupt", __osTimerInterrupt_recomp},
    {"__osTimerServicesInit", __osTimerServicesInit_recomp},
    {"__osSetTimerIntr", __osSetTimerIntr_recomp},
    {"__osVoiceCheckResult", __osVoiceCheckResult_recomp},
    {"__osVoiceContRead36", __osVoiceContRead36_recomp},
    {"__osVoiceContWrite20", __osVoiceContWrite20_recomp},
    {"__osVoiceContWrite4", __osVoiceContWrite4_recomp},
    {"__osVoiceContRead2", __osVoiceContRead2_recomp},
    {"__osVoiceSetADConverter", __osVoiceSetADConverter_recomp},
    {"__osVoiceContDataCrc", __osVoiceContDataCrc_recomp},
    {"__osVoiceGetStatus", __osVoiceGetStatus_recomp},
    {"corrupted", corrupted_recomp},
    {"corrupted_init", corrupted_init_recomp},
    {"__osExceptionPreamble", __osExceptionPreamble_recomp},
    {"__osException", __osException_recomp},
    {"__ptExceptionPreamble", __ptExceptionPreamble_recomp},
    {"__ptException", __ptException_recomp},
    {"send_mesg", send_mesg_recomp},
    {"handle_CpU", handle_CpU_recomp},
    {"__osEnqueueAndYield", __osEnqueueAndYield_recomp},
    {"__osEnqueueThread", __osEnqueueThread_recomp},
    {"__osPopThread", __osPopThread_recomp},
    {"__osNop", __osNop_recomp},
    {"__osDispatchThread", __osDispatchThread_recomp},
    {"__osCleanupThread", __osCleanupThread_recomp},
    {"osGetCurrFaultedThread", osGetCurrFaultedThread_recomp},
    {"osGetNextFaultedThread", osGetNextFaultedThread_recomp},
    {"osGetIntMask", osGetIntMask_recomp},
    {"__osSetGlobalIntMask", __osSetGlobalIntMask_recomp},
    {"__osResetGlobalIntMask", __osResetGlobalIntMask_recomp},
    {"osMapTLB", osMapTLB_recomp},
    {"osUnmapTLB", osUnmapTLB_recomp},
    {"osUnmapTLBAll", osUnmapTLBAll_recomp},
    {"osSetTLBASID", osSetTLBASID_recomp},
    {"osMapTLBRdb", osMapTLBRdb_recomp},
    {"__osGetTLBHi", __osGetTLBHi_recomp},
    {"__osGetTLBLo0", __osGetTLBLo0_recomp},
    {"__osGetTLBLo1", __osGetTLBLo1_recomp},
    {"__osGetTLBPageMask", __osGetTLBPageMask_recomp},
    {"__osGetTLBASID", __osGetTLBASID_recomp},
    {"__osProbeTLB", __osProbeTLB_recomp},
    {"__osSetCount", __osSetCount_recomp},
    {"__osSetSR", __osSetSR_recomp},
    {"__osGetSR", __osGetSR_recomp},
    {"__osSetCause", __osSetCause_recomp},
    {"__osGetCause", __osGetCause_recomp},
    {"__osSetCompare", __osSetCompare_recomp},
    {"__osGetCompare", __osGetCompare_recomp},
    {"__osSetConfig", __osSetConfig_recomp},
    {"__osGetConfig", __osGetConfig_recomp},
    {"__osSetWatchLo", __osSetWatchLo_recomp},
    {"__osGetWatchLo", __osGetWatchLo_recomp},
    {"rspbootTextStart", rspbootTextStart_recomp},
    {"gspF3DEX2_fifoTextStart", gspF3DEX2_fifoTextStart_recomp},
    {"gspS2DEX2_fifoTextStart", gspS2DEX2_fifoTextStart_recomp},
    {"gspL3DEX2_fifoTextStart", gspL3DEX2_fifoTextStart_recomp},
    {"msp_proutSyncPrintf", msp_proutSyncPrintf_recomp},
    {"kmc_proutSyncPrintf", kmc_proutSyncPrintf_recomp},
    {"isPrintfInit", isPrintfInit_recomp},
    {"__isExpJP", __isExpJP_recomp},
    {"__isExp", __isExp_recomp},
    {"__rmonSendData", __rmonSendData_recomp},
    {"__rmonWriteMem", __rmonWriteMem_recomp},
    {"__rmonReadWordAt", __rmonReadWordAt_recomp},
    {"__rmonWriteWordTo", __rmonWriteWordTo_recomp},
    {"__rmonSetSRegs", __rmonSetSRegs_recomp},
    {"__rmonSetVRegs", __rmonSetVRegs_recomp},
    {"__rmonStopThread", __rmonStopThread_recomp},
    {"__rmonGetThreadStatus", __rmonGetThreadStatus_recomp},
    {"__rmonGetVRegs", __rmonGetVRegs_recomp},
    {"__rmonHitSpBreak", __rmonHitSpBreak_recomp},
    {"__rmonRunThread", __rmonRunThread_recomp},
    {"__rmonClearBreak", __rmonClearBreak_recomp},
    {"__rmonGetBranchTarget", __rmonGetBranchTarget_recomp},
    {"__rmonGetSRegs", __rmonGetSRegs_recomp},
    {"__rmonSetBreak", __rmonSetBreak_recomp},
    {"__rmonReadMem", __rmonReadMem_recomp},
    {"__rmonCopyWords", __rmonCopyWords_recomp},
    {"__rmonExecute", __rmonExecute_recomp},
    {"__rmonGetExceptionStatus", __rmonGetExceptionStatus_recomp},
    {"__rmonGetExeName", __rmonGetExeName_recomp},
    {"__rmonGetFRegisters", __rmonGetFRegisters_recomp},
    {"__rmonGetGRegisters", __rmonGetGRegisters_recomp},
    {"__rmonGetRegionCount", __rmonGetRegionCount_recomp},
    {"__rmonGetRegions", __rmonGetRegions_recomp},
    {"__rmonGetRegisterContents", __rmonGetRegisterContents_recomp},
    {"__rmonGetTCB", __rmonGetTCB_recomp},
    {"__rmonHitBreak", __rmonHitBreak_recomp},
    {"__rmonHitCpuFault", __rmonHitCpuFault_recomp},
    {"__rmonIdleRCP", __rmonIdleRCP_recomp},
    {"__rmonInit", __rmonInit_recomp},
    {"__rmonIOflush", __rmonIOflush_recomp},
    {"__rmonIOhandler", __rmonIOhandler_recomp},
    {"__rmonIOputw", __rmonIOputw_recomp},
    {"__rmonListBreak", __rmonListBreak_recomp},
    {"__rmonListProcesses", __rmonListProcesses_recomp},
    {"__rmonListThreads", __rmonListThreads_recomp},
    {"__rmonLoadProgram", __rmonLoadProgram_recomp},
    {"__rmonMaskIdleThreadInts", __rmonMaskIdleThreadInts_recomp},
    {"__rmonMemcpy", __rmonMemcpy_recomp},
    {"__rmonPanic", __rmonPanic_recomp},
    {"__rmonRCPrunning", __rmonRCPrunning_recomp},
    {"__rmonRunRCP", __rmonRunRCP_recomp},
    {"__rmonSendFault", __rmonSendFault_recomp},
    {"__rmonSendHeader", __rmonSendHeader_recomp},
    {"__rmonSendReply", __rmonSendReply_recomp},
    {"__rmonSetComm", __rmonSetComm_recomp},
    {"__rmonSetFault", __rmonSetFault_recomp},
    {"__rmonSetFRegisters", __rmonSetFRegisters_recomp},
    {"__rmonSetGRegisters", __rmonSetGRegisters_recomp},
    {"__rmonSetSingleStep", __rmonSetSingleStep_recomp},
    {"__rmonStepRCP", __rmonStepRCP_recomp},
    {"__rmonStopUserThreads", __rmonStopUserThreads_recomp},
    {"__rmonThreadStatus", __rmonThreadStatus_recomp},
    {"__rmon", __rmon_recomp},
    {"rmonFindFaultedThreads", rmonFindFaultedThreads_recomp},
    {"rmonMain", rmonMain_recomp},
    {"rmonPrintf", rmonPrintf_recomp},
    {"rmonGetRcpRegister", rmonGetRcpRegister_recomp},
    {"kdebugserver", kdebugserver_recomp},
    {"send", send_recomp},
    {"__ll_lshift", __ll_lshift_recomp},
    {"__ll_mod", __ll_mod_recomp},
    {"__ll_rem", __ll_rem_recomp},
    {"__ll_rshift", __ll_rshift_recomp},
    {"__ull_divremi", __ull_divremi_recomp},
    {"__ull_rshift", __ull_rshift_recomp},
    {"__d_to_ll", __d_to_ll_recomp},
    {"__f_to_ll", __f_to_ll_recomp},
    {"__d_to_ull", __d_to_ull_recomp},
    {"__f_to_ull", __f_to_ull_recomp},
    {"__ll_to_d", __ll_to_d_recomp},
    {"__ll_to_f", __ll_to_f_recomp},
    {"setjmp", setjmp_recomp},
    {"longjmp", longjmp_recomp},
    {"func_8025C29C", func_8025C29C_recomp},
    {"func_8025C240", func_8025C240_recomp},
    {"func_8025C288", func_8025C288_recomp},
    {"LoadStoreSU", LoadStoreSU_recomp},
    {"LoadStoreVU", LoadStoreVU_recomp},
    {"SetUpForRCPop", SetUpForRCPop_recomp},
    {"CleanupFromRCPop", CleanupFromRCPop_recomp},
    {"SetTempBreakpoint", SetTempBreakpoint_recomp},
    {"ClearTempBreakpoint", ClearTempBreakpoint_recomp},
    {"IsJump", IsJump_recomp},
    {"rmonSendBreakMessage", rmonSendBreakMessage_recomp},
    {"string_to_u32", string_to_u32_recomp},
    {"send_packet", send_packet_recomp},
    {"clear_IP6", clear_IP6_recomp},
    {nullptr, nullptr},
};
