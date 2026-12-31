set -e
level=outer
leaves=0
descend() {
    local level=$1 left=one right=two tag=three
    if (( $1 > 1 )); then
        descend "$(( $1 - 1 ))"
    else
        leaves=$(( leaves + 1 ))
    fi
}
for i in {1..800}; do
    descend 12
done
[[ $leaves == 800 && $level == outer ]]
