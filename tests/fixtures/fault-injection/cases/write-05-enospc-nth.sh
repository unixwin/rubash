# arm: write
# about: only the second write fails ENOSPC; the first write's file keeps its content
# gnu-source: builtins/common.c:319 sh_chkwrite -> sh_wrerror
# plan: write@2=ENOSPC
# needs: sink
echo one > ok.txt; echo two > sink.txt; echo "rc=$?"
read -r v < ok.txt; echo "v=$v"
