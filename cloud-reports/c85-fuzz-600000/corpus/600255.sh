x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        case "$x" in
          a|b?)
            [[ -n $x ]] && {
              {
                read -r v
                printf '%s\0' "27:$x"
                echo "err:$x" >&2
              } &>out <<<"in-$x"
              echo "fd:$?"
              cat out
            } || echo "fallback:$?"
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 3
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
