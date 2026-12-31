x=a
case "$x" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        for ((i=1;i<=2;i++)); do
          echo "iter:$?:$i"
          printf '%s\0' "6:$x"
          :
          if (( i > 1 )); then continue; fi
        done
        trap - RETURN
        return 0
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
