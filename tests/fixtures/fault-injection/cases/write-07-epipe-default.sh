# arm: write
# about: EPIPE with SIGPIPE at its default disposition: the shell itself dies of SIGPIPE (128+13)
# gnu-source: the kernel delivers SIGPIPE on the write(2); sig.c leaves SIGPIPE at SIG_DFL for a non-interactive shell
# plan: write@1=EPIPE
# gnu-prelude: exec 3> >(:); wait $!
# rubash-prelude: exec 3> sink.txt
echo payload >&3; echo "rc=$?"
echo after
