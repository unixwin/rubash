# arm: write
# about: EPIPE with SIGPIPE ignored: the write error is reported and the shell continues
# gnu-source: builtins/common.c:319 sh_chkwrite -> sh_wrerror (DONT_REPORT_BROKEN_PIPE_WRITE_ERRORS is off by default, config-top.h)
# plan: write@1=EPIPE
# gnu-prelude: exec 3> >(:); wait $!
# rubash-prelude: exec 3> sink.txt
trap '' PIPE; echo payload >&3; echo "rc=$?"
