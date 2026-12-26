# Observe the host NOR model through its last restore, after both early
# progress messages. No device transport or production entry point is used.
set observed_cuts {}
set rejected_damage {}
proc record_restore {command code result op} {
    if {$command ne "trial restore"} { error "unexpected recovery operation" }
    if {$code == 0} {
        lappend ::observed_cuts $::cut
    } elseif {$code == 1} {
        lappend ::rejected_damage $::sector $::index
    } else {
        error "unexpected recovery result"
    }
}
proc begin_cut_checks {name index op} {
    trace remove variable ::cut write begin_cut_checks
    trace add execution ::trial leave record_restore
}
trace add variable ::cut write begin_cut_checks
source [file join [file dirname [info script]] .. .. devices firmware fr8029d-bringup tools test_flash_trial.tcl]
if {[llength $observed_cuts] != 34 || [llength [lsort -unique $observed_cuts]] != 34 ||
    $observed_cuts ne $cuts ||
    $rejected_damage ne {app 10 header 32 header 56}} {
    error "incomplete NOR restore coverage"
}
puts "34 NOR interruptions recovered and 3 damaged inputs rejected."
