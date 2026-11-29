#include "response.hpp"
#include <filesystem>
#include <iostream>

int main() {
    std::cout << "alpha " << project_response() << ' ' << project_checksum(1) << '\n';
    std::cout << std::filesystem::current_path().string() << '\n';
}
