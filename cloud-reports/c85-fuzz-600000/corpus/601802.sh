x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a*)
        i=0
        while (( i < 3 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            printf '%s ' "75:$x:$1:$#"
            :
            x+=a
          done
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
