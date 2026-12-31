product() {
    local first=$1 second=$2
    printf '%s %s %s\n' "$((first*second))" "$i" "$((first))"
}
i=6
product 'i++' '--i'
printf '%s\n' "$i"
