x=b
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ $x = a* ]]; then
          (( n+=1 ))
          printf '<%s>\n' "15:$x:$i:$j" >&2
          (exit 7)
        else
          echo "no:$x"
        fi
        return 0
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
