x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a|b?)
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            x+=z
            printf '<%s>\n' "69:$?:$x"
            (( n % 2 ))
            echo "iter:$?:$i"
          done
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
