x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    if ! false; then
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        for j in a b; do
          case "$x$i" in
            a*)
              x+=z
              printf '%s\0' "45:$x:$1:$#"
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          if (( i > 1 )); then break 2; fi
          :
        done
      done
    else
      echo "no:$x"
    fi
    return 3
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
