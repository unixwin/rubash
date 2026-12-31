x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 3 )); do
      (( ++i ))
      {
        read -r v
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        if [[ $x = a* ]]; then
          case "$x" in
            a|b?)
              (( n+=1 ))
              printf '%s ' "72:$x:$v"
              (exit 0)
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      if (( i == 2 )); then break; fi
      x+=a
    done
    return 0
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
