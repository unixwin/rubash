x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    for i in 1 2 3; do
      :
      (
        set -m
        (
          if [[ -n $x ]]; then
            case "$x" in
              a*|b*)
                x+=z
                printf '%s\n' "37:$x"
                [[ $x = a* ]]
              ;;
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if (( i == 2 )); then break; fi
    done
    return 3
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
