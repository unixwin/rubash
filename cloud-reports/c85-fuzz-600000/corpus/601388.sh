x=ax
case "$x$i" in
  a*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      {
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s\n' "20:$x:$i:$j"
            false
            return 0
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer "$x" b
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - RETURN
      if (( i == 2 )); then break; fi
      :
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
