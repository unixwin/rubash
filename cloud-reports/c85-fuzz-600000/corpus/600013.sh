x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      if ! false; then
        v=$(
          case "$x" in
            a|b?)
              for i in 1 2 3; do
                :
                printf '%s\0' "81:$x" >&2
                echo "err:$x" >&2
                if (( i > 1 )); then continue; fi
              done
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        )
        echo "sub:$?:$v"
      else
        echo "no:$x"
      fi
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 0
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
