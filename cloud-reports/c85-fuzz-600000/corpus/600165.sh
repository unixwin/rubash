x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      case "$x" in
        a|b?)
          (
            set -m
            (
              {
                ! false && {
                  printf '%s\n' "1:$x"
                  (( n % 2 ))
                } || echo "fallback:$?"
              } >>out 2>&1
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              exit "$?"
            ) &
            wait %1
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if [[ $x = b* ]]; then continue; fi
    done
    return "$?"
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
