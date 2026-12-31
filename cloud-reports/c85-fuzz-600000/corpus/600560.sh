x=ab
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "ERR:$?:$x"' ERR
        for i in 1 2 3; do
          x+=z
          printf '%s\n' "22:$x:$i:$j"
          false
          if [[ $x = b* ]]; then continue; fi
          echo "iter:$?:$i"
        done
        trap - ERR
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
