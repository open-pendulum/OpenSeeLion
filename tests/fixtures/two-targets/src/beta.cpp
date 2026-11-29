#include "response.hpp"
#include <filesystem>
#include <iostream>

int main() {
    std::cout << "beta " << project_response() << ' ' << project_checksum(2) << '\n';
    std::cout << std::filesystem::current_path().string() << '\n';
}
