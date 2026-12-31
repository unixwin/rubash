x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      case "$x" in
        a|b?)
          if [[ -n $x ]]; then
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              if (( i > 1 )); then continue; fi
              printf '%s\n' "30:$x:$v" >&2
              :
              :
            done
          else
            echo "no:$x"
          fi
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 0
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
