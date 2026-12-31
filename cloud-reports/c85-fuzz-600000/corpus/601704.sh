x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      for ((i=1;i<=2;i++)); do
        (
          (
            case "$x" in
              a*|b*)
                x+=z
                printf '%s\n' "23:$?:$x" >&2
                (exit 7)
              ;;
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
        if (( i > 1 )); then continue; fi
        :
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
