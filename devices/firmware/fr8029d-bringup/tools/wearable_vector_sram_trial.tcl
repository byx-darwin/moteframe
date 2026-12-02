# Source gatt_notify_sram_trial.tcl first. Use a new output directory per run.
# Accept only a raw binary from a locally built wearable-vector-probe.
proc run_wearable_vectors {binary output} {
    set size [file size $binary]
    if {$size < 324 || $size > 65536 || $size % 4} {error "Unexpected SRAM probe size"}
    if {[file exists $output]} {error "Trial output already exists"}
    set reset_entry [notify_core_check]
    if {[fr802x.cpu curstate] ne "running" || [read_memory 0xe000ed08 32 1] != 0x10002000} {
        error "Expected the resident FR8029D application to be running"
    }
    file mkdir $output
    set breakpoint 0
    set result [catch {
        halt 2000
        dump_image $output/before.bin 0x10000000 1048576
        if {[file size $output/before.bin] != 1048576} {error "Short preflight capture"}
        bp $reset_entry 2 hw
        set breakpoint 1
        reset run
        wait_halt 10000
        if {[dict get [get_reg -force {pc}] pc] != $reset_entry} {error "Wrong resident reset PC"}
        rbp $reset_entry
        set breakpoint 0

        load_image $binary 0x20008000 bin
        verify_image $binary 0x20008000 bin
        lassign [read_memory 0x20008000 32 2] msp entry
        if {$msp != 0x20008000 || !($entry & 1) ||
            $entry < 0x20008141 || $entry >= 0x20008000 + $size} {error "Wrong SRAM reset vectors"}
        notify_sram_write_checked 0x20006f00 [lrepeat 11 0]
        set_reg [dict create xPSR 0x01000000 control 0 msp $msp primask 1]
        resume [expr {$entry & ~1}]
        for {set i 0} {$i < 100 && [read_memory 0x20006f00 32 1] != 0x52325246} {incr i} {
            sleep 20
        }
        set fields [read_memory 0x20006f00 32 11]
        echo "WEARABLE_VECTOR_REPORT $fields"
        if {[read_memory 0xe000ed08 32 1] != 0x20008000 ||
            [lindex $fields 0] != 0x52325246 || [lindex $fields 2] != 1 ||
            [lindex $fields 3] != 0x410fd210 || [lindex $fields 4] != 0x10002000 ||
            [lindex $fields 8] != 0x32305257 || [lindex $fields 9] != 0x1ffff ||
            [lindex $fields 10] != 17} {error "SRAM protocol vectors failed"}
    } reason]
    if {$breakpoint} {catch {rbp $reset_entry}}
    notify_reset_stock
    set postflight [catch {
        halt 2000
        dump_image $output/after.bin 0x10000000 1048576
        if {[file size $output/after.bin] != 1048576} {error "Short postflight capture"}
        verify_image $output/before.bin 0x10000000 bin
    } post_error]
    resume
    echo "RESIDENT_STATE=[fr802x.cpu curstate] VTOR=[read_memory 0xe000ed08 32 1]"
    if {$postflight} {error $post_error}
    if {$result} {error $reason}
    echo "WEARABLE_VECTORS_PASSED COUNT=17 VERIFIED_FLASH_BYTES=1048576"
}
